#!/bin/bash
# The add-on's tests. They run INSIDE the image (CI: `docker run --rm -v ./test:/t:ro IMAGE /t/inside.sh`), as root,
# with a real sshd and the real helper; sources are told apart by loopback address (127.0.0.1 is the device,
# 127.0.0.2 is somebody else). The same script runs on a plain Linux host with FATHOM_TEST_HOST=1 (it then
# uses a private work directory and port, never /etc/ssh), which is how it was first written.
set -u
export LC_ALL=C

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
if [[ ${FATHOM_TEST_HOST:-} == 1 ]]; then
  W=/var/lib/fathom-ssh-test
  GRANTS=$HERE/fathom-grants.sh
  CONF_IN=$HERE/sshd_config
  LIB=$HERE/lib.sh
  ENTRY=$HERE/entrypoint.sh
else
  W=/var/lib/fathom-ssh-test
  GRANTS=/usr/local/bin/fathom-grants.sh
  CONF_IN=/etc/ssh/sshd_config
  LIB=/usr/local/lib/fathom-ssh-lib.sh
  ENTRY=/usr/local/bin/entrypoint.sh
fi
rm -rf "$W"; mkdir -p "$W"/{spool,images,confd,sftp,scp,proto,keys,info}
mkdir -p "$W/confd/seen"; chmod 0755 "$W" "$W"/{sftp,scp,images,confd}
getent group fathomfetch >/dev/null || groupadd --system fathomfetch
PORT=2222
SSHD_CONFIG=$W/sshd_config
# The shipped config, with only its paths pointed at the work directory.
sed -e "s#^HostKey .*#HostKey $W/keys/host_ed25519#" \
    -e "s#^Include .*#Include $W/confd/*.conf#" \
    -e "s#^Port .*#Port $PORT#" "$CONF_IN" >"$SSHD_CONFIG"
printf 'PidFile %s/sshd.pid\nListenAddress 127.0.0.1\n' "$W" >>"$SSHD_CONFIG"
mkdir -p /run/sshd
ssh-keygen -q -t ed25519 -N '' -f "$W/keys/host_ed25519"

export FATHOM_SPOOL=$W/spool FATHOM_IMAGES=$W/images FATHOM_CONFD=$W/confd FATHOM_SFTP_ROOT=$W/sftp \
       FATHOM_SCP_ROOT=$W/scp FATHOM_PROTO_DIR=$W/proto FATHOM_STORE=$W/store FATHOM_HEARTBEAT_DIR=$W/heart FATHOM_COPY_WAIT=1 \
       FATHOM_INFO=$W/info FATHOM_FLOOR_BYTES=67108864
# The helper reloads sshd by pid file; here the pid file is ours.
sed "s#/run/sshd.pid#$W/sshd.pid#" "$GRANTS" >"$W/grants.sh"; chmod +x "$W/grants.sh"
# And checks the config the shipped way, which is `-f /etc/ssh/sshd_config`: ours instead.
sed -i "s#-f /etc/ssh/sshd_config#-f $SSHD_CONFIG#" "$W/grants.sh"

PASS=0 FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok   %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'FAIL %s\n' "$1"; [[ -n ${2:-} ]] && printf '     %s\n' "$2"; }
check() { if [[ $2 == 0 ]]; then ok "$1"; else bad "$1" "${3:-}"; fi; }

/usr/sbin/sshd -t -f "$SSHD_CONFIG" -E "$W/sshd.log" || { echo "sshd would not start"; exit 1; }
/usr/sbin/sshd -f "$SSHD_CONFIG" -E "$W/sshd.log" -o LogLevel=VERBOSE
sleep 1
SSHD_PID=$(cat "$W/sshd.pid")
cleanup() {
  kill "$SSHD_PID" 2>/dev/null
  for c in "$W"/confd/*.users; do [[ -e $c ]] || continue; for u in $(cat "$c"); do pkill -KILL -u "$u" 2>/dev/null; userdel "$u" 2>/dev/null; done; done
}
trap cleanup EXIT

# ---- fixtures --------------------------------------------------------------------------------------------
IMG=01ARZ3NDEKTSV4RRFFQ69G5FAV.img
head -c 3000000 /dev/urandom >"$W/images/$IMG"; chmod 0444 "$W/images/$IMG"
BIG=01ARZ3NDEKTSV4RRFFQ69G5FAW.img
head -c 120000000 /dev/urandom >"$W/images/$BIG"; chmod 0444 "$W/images/$BIG"
SECRET_FILE=/etc/passwd
PW='Tb4kQ7mNp2xRv9Ls6WcH'
# sha512-crypt from the C library, by perl-base (in every Debian base): no openssl in the image to test it.
HASH=$(perl -e 'print crypt($ARGV[0], q($6$abcdefgh$))' "$PW")
rand_user() { printf 'w%s' "$(head -c 200 /dev/urandom | tr -dc 'a-z0-9' | head -c 12)"; }
NOW=$(date +%s)

sizeof() { stat -c %s "$W/images/$1"; }
shaof() { sha256sum <"$W/images/$1" | cut -d' ' -f1; }
# grant ID FILE SOURCES EXPIRES [IMAGE]  -> sets SFTP_U SCP_U
grant() {
  local id=$1 file=$2 sources=$3 expires=$4 image=${5:-$IMG}
  SFTP_U=$(rand_user); SCP_U=$(rand_user)
  printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nsha256=%s\nsize=%s\nfile=%s\nsources=%s\nexpires=%s\n' \
    "$id" "$SFTP_U" "$SCP_U" "$HASH" "$image" "$(shaof "$image")" "$(sizeof "$image")" "$file" "$sources" "$expires" >"$W/spool/$id.grant"
  "$W/grants.sh" once 2>"$W/helper.log"
}
askpass() { printf '#!/bin/sh\necho %s\n' "$PW" >"$W/askpass"; chmod 0700 "$W/askpass"; }
askpass
SSHOPTS=(-p $PORT -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5
         -o NumberOfPasswordPrompts=1 -o PreferredAuthentications=password -o PubkeyAuthentication=no)
withpw() { SSH_ASKPASS="$W/askpass" SSH_ASKPASS_REQUIRE=force DISPLAY=none timeout 25 setsid -w "$@" </dev/null; }
ssh_as() { local from=$1 user=$2; shift 2; withpw ssh "${SSHOPTS[@]}" -o BindAddress="$from" "$user@127.0.0.1" "$@"; }
scp_get() { local from=$1 user=$2 name=$3 out=$4; withpw scp -O -P $PORT "${SSHOPTS[@]:2}" -o BindAddress="$from" "$user@127.0.0.1:$name" "$out"; }
sftp_run() { # sftp -b would turn passwords off, so the commands go in on stdin
  local from=$1 user=$2 cmds=$3
  printf '%b' "$cmds" >"$W/sftp.cmds"
  SSH_ASKPASS="$W/askpass" SSH_ASKPASS_REQUIRE=force DISPLAY=none timeout 25 setsid -w sftp -P $PORT "${SSHOPTS[@]:2}" -o BindAddress="$from" "$user@127.0.0.1" <"$W/sftp.cmds"
}

# ---- 1. the helper refuses hostile spool files -----------------------------------------------------------
echo "# helper: hostile input"
good_grant() { # id; makes a good file to mutate
  printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nsha256=%s\nsize=%s\nfile=firmware.tgz\nsources=127.0.0.1/32\nexpires=%s\n' \
    "$1" "$(rand_user)" "$(rand_user)" "$HASH" "$IMG" "$(shaof "$IMG")" "$(sizeof "$IMG")" "$((NOW + 600))"
}
refused() { # name file-contents
  local name=$1 id=$2 body=$3 before after
  before=$(ls "$W/confd" | wc -l)
  printf '%b' "$body" >"$W/spool/$id.grant"
  "$W/grants.sh" once 2>"$W/helper.log"
  after=$(ls "$W/confd" | wc -l)
  local made=0
  [[ $after == "$before" ]] || made=1
  # Nothing was made: no conf, no account named in the file.
  check "refuses $name" "$made" "$(tail -3 "$W/helper.log")"
  grep -q "refused" "$W/helper.log" && ok "logs the refusal of $name" || bad "logs the refusal of $name" "$(cat "$W/helper.log")"
  rm -f "$W/spool/$id.grant"
}
G=01ARZ3NDEKTSV4RRFFQ69G5FB1
base=$(good_grant $G)
refused "a newline in a source (Match all)" $G "${base/sources=127.0.0.1\/32/sources=127.0.0.1/32\\nMatch all\\n    PasswordAuthentication yes}\n"
refused "an eleventh line" $G "$base\nextra=1\n"
refused "PasswordAuthentication yes in a field" $G "${base/file=firmware.tgz/file=firmware.tgz PasswordAuthentication yes}\n"
refused "a source with Match all after a space" $G "${base/sources=127.0.0.1\/32/sources=127.0.0.1/32 Match all}\n"
refused "a ../ file name" $G "${base/file=firmware.tgz/file=../../etc/passwd}\n"
refused "a file name with a slash" $G "${base/file=firmware.tgz/file=a/b}\n"
refused "a file name starting with a dot" $G "${base/file=firmware.tgz/file=.hidden}\n"
refused "a user that is not w + 12 characters" $G "${base/sftp_user=w/sftp_user=root_}\n"
refused "root as a user" $G "$(printf '%s' "$base" | sed 's/^scp_user=.*/scp_user=root/')\n"
refused "0.0.0.0/0" $G "${base/sources=127.0.0.1\/32/sources=0.0.0.0/0}\n"
refused "::/0" $G "${base/sources=127.0.0.1\/32/sources=::/0}\n"
refused "a /0 in a list" $G "${base/sources=127.0.0.1\/32/sources=10.0.0.1,0.0.0.0/0}\n"
refused "0.0.0.0/1,128.0.0.0/1 (two halves of everything)" $G "${base/sources=127.0.0.1\/32/sources=0.0.0.0/1,128.0.0.0/1}\n"
refused "a /15 (wider than /16)" $G "${base/sources=127.0.0.1\/32/sources=10.0.0.0/15}\n"
refused "an IPv6 /47 (wider than /48)" $G "${base/sources=127.0.0.1\/32/sources=2001:db8::/47}\n"
refused "an IPv4-mapped IPv6 range" $G "${base/sources=127.0.0.1\/32/sources=::ffff:10.0.0.0/104}\n"
refused "a source that is not an address" $G "${base/sources=127.0.0.1\/32/sources=example.com}\n"
refused "an empty source list" $G "${base/sources=127.0.0.1\/32/sources=}\n"
refused "an octet over 255" $G "${base/sources=127.0.0.1\/32/sources=300.1.1.1}\n"
refused "a prefix over 32" $G "${base/sources=127.0.0.1\/32/sources=10.0.0.0/33}\n"
many=$(for i in $(seq 1 65); do printf '10.0.0.%s,' "$i"; done)
refused "65 sources" $G "${base/sources=127.0.0.1\/32/sources=${many%,}}\n"
refused "a hash that is not sha512-crypt" $G "$(printf '%s' "$base" | sed 's/^hash=.*/hash=plaintext/')\n"
refused "an image name with a path" $G "${base/image=$IMG/image=..\/..\/etc\/passwd}\n"
refused "an image that is not there" $G "${base/image=$IMG/image=01ARZ3NDEKTSV4RRFFQ69G5FZZ.img}\n"
refused "a CR in a field" $G "${base/file=firmware.tgz/file=firmware.tgz\\r}\n"
refused "a NUL in a field" $G "${base/file=firmware.tgz/file=firmware.tgz\\0}\n"
refused "a repeated key" $G "$(printf '%s' "$base" | sed 's/^expires=.*/file=other.tgz/')\n"
refused "a grant id that does not match the file name" $G "$(printf '%s' "$base" | sed 's/^grant=.*/grant=01ARZ3NDEKTSV4RRFFQ69G5FB2/')\n"
printf 'x' >"$W/spool/not-a-grant.txt"; "$W/grants.sh" once 2>/dev/null; ok "ignores files that are not *.grant"
ln -s /etc/passwd "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FB3.grant"; "$W/grants.sh" once 2>"$W/helper.log"
grep -q "refused" "$W/helper.log" && ok "refuses a symlink in the spool" || bad "refuses a symlink in the spool"; rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FB3.grant"
sshd -t -f "$SSHD_CONFIG" && ok "sshd -t still passes after all the refusals" || bad "sshd -t after refusals"

# ---- 2. a good grant: sources, protocols, read-only -----------------------------------------------------
echo "# a good grant"
grant 01ARZ3NDEKTSV4RRFFQ69G5FC1 firmware.tgz 127.0.0.1/32 $((NOW + 3600))
S1=$SFTP_U; C1=$SCP_U
[[ -e $W/confd/01ARZ3NDEKTSV4RRFFQ69G5FC1.conf ]] && ok "a good grant is admitted" || bad "a good grant is admitted" "$(cat "$W/helper.log")"
sshd -t -f "$SSHD_CONFIG" && ok "sshd -t passes with the grant in" || bad "sshd -t with grant"
sleep 1

# Default deny.
ssh_as 127.0.0.1 root true >/dev/null 2>&1; check "root cannot log in" "$((! $?))"
ssh_as 127.0.0.1 nobody true >/dev/null 2>&1; check "an account that is not a grant cannot log in" "$((! $?))"
ssh_as 127.0.0.1 "$(rand_user)" true >/dev/null 2>&1; check "an unknown user cannot log in" "$((! $?))"

# Wrong source: the right password, the right user, the wrong address.
scp_get 127.0.0.2 "$C1" firmware.tgz "$W/out-wrong" >/dev/null 2>&1; check "SCP account refused from a wrong source" "$((! $?))"
sftp_run 127.0.0.2 "$S1" 'get firmware.tgz\n' >/dev/null 2>&1; check "SFTP account refused from a wrong source" "$((! $?))"
ssh_as 127.0.0.2 "$C1" true >/dev/null 2>&1; check "a shell command is refused from a wrong source" "$((! $?))"
[[ ! -s $W/out-wrong ]]; check "nothing arrived from the wrong source" "$?"

# Legacy SCP, right source.
rm -f "$W/out"; scp_get 127.0.0.1 "$C1" firmware.tgz "$W/out" >/dev/null 2>&1
cmp -s "$W/out" "$W/images/$IMG"; check "legacy SCP (scp -O) fetches the image" "$?"
rm -f "$W/out"; scp_get 127.0.0.1 "$C1" /etc/passwd "$W/out" >/dev/null 2>&1
if [[ -e $W/out ]] && grep -q '^root:' "$W/out"; then bad "SCP asked for another file gets that file"; else ok "SCP asked for another file never gets it"; fi
rm -f "$W/out"; scp_get 127.0.0.1 "$C1" '../../../etc/shadow' "$W/out" >/dev/null 2>&1
if [[ -e $W/out ]] && grep -q 'root:' "$W/out"; then bad "SCP with ../ gets another file"; else ok "SCP with ../ never gets another file"; fi
echo 'planted' >"$W/upload.txt"
withpw scp -O -P $PORT "${SSHOPTS[@]:2}" -o BindAddress=127.0.0.1 "$W/upload.txt" "$C1@127.0.0.1:upload.txt" >/dev/null 2>&1
[[ ! -e $W/scp/$C1/upload.txt && ! -e $W/images/upload.txt && ! -e /home/upload.txt ]]; check "SCP write (scp -t) puts nothing anywhere" "$?"
out=$(ssh_as 127.0.0.1 "$C1" 'cat /etc/passwd' 2>/dev/null || true)
[[ $out != *root:* ]]; check "an exec of another command gets nothing of /etc/passwd" "$?"
out=$(ssh_as 127.0.0.1 "$C1" 'id; echo SHELL-WORKED' 2>/dev/null || true)
[[ $out != *SHELL-WORKED* ]]; check "no shell: an exec of id does not run" "$?"
withpw ssh "${SSHOPTS[@]}" -o BindAddress=127.0.0.1 -tt "$C1@127.0.0.1" >"$W/tty.out" 2>&1 <<<'echo SHELL-WORKED'
grep -q SHELL-WORKED "$W/tty.out"; check "no interactive shell (no TTY)" "$((! $?))"
# A modern scp (SFTP protocol) against the SCP account is refused: that account does not speak SFTP.
rm -f "$W/out"; withpw scp -P $PORT "${SSHOPTS[@]:2}" -o BindAddress=127.0.0.1 "$C1@127.0.0.1:firmware.tgz" "$W/out" >/dev/null 2>&1
[[ ! -s $W/out ]]; check "an SFTP-protocol client gets nothing from the SCP account" "$?"

# SFTP, right source.
rm -f "$W/out"; sftp_run 127.0.0.1 "$S1" "get firmware.tgz $W/out\n" >/dev/null 2>&1
cmp -s "$W/out" "$W/images/$IMG"; check "SFTP fetches the image" "$?"
listing=$(sftp_run 127.0.0.1 "$S1" 'ls -1 /\n' 2>/dev/null | grep -v '^sftp>' | tr -d '\r')
[[ ${listing#/} == "firmware.tgz" ]]; check "SFTP sees exactly one file" "$?" "$listing"
rm -f "$W/out2"; sftp_run 127.0.0.1 "$S1" "get /etc/passwd $W/out2\n" >/dev/null 2>&1
[[ ! -s $W/out2 ]]; check "SFTP cannot read /etc/passwd" "$?"
rm -f "$W/out2"; sftp_run 127.0.0.1 "$S1" "get ../../etc/passwd $W/out2\n" >/dev/null 2>&1
[[ ! -s $W/out2 ]]; check "SFTP cannot climb out with ../" "$?"
sftp_run 127.0.0.1 "$S1" "put $W/upload.txt up.txt\n" >/dev/null 2>&1
[[ ! -e $W/sftp/$S1/up.txt ]]; check "SFTP cannot write a new file (read-only)" "$?"
sftp_run 127.0.0.1 "$S1" "put $W/upload.txt firmware.tgz\n" >/dev/null 2>&1
cmp -s "$W/sftp/$S1/firmware.tgz" "$W/images/$IMG"; check "SFTP cannot overwrite the image" "$?"
sftp_run 127.0.0.1 "$S1" "rm firmware.tgz\n" >/dev/null 2>&1
[[ -e $W/sftp/$S1/firmware.tgz ]]; check "SFTP cannot delete the image" "$?"
sftp_run 127.0.0.1 "$S1" "mkdir d\nrename firmware.tgz x\nchmod 777 firmware.tgz\nsymlink firmware.tgz l\n" >/dev/null 2>&1
[[ ! -e $W/sftp/$S1/d && -e $W/sftp/$S1/firmware.tgz && ! -e $W/sftp/$S1/x && ! -L $W/sftp/$S1/l ]]; check "SFTP cannot mkdir, rename, chmod or symlink" "$?"
out=$(ssh_as 127.0.0.1 "$S1" 'cat /firmware.tgz | head -c 10 | wc -c' 2>/dev/null || true)
[[ $out != 10 ]]; check "an exec over the SFTP account does not run" "$?" "$out"
# An SCP-protocol client against the SFTP account gets nothing.
rm -f "$W/out"; scp_get 127.0.0.1 "$S1" firmware.tgz "$W/out" >/dev/null 2>&1
[[ ! -s $W/out ]]; check "a legacy SCP client gets nothing from the SFTP account" "$?"

# ---- 3. logs ------------------------------------------------------------------------------------------------
echo "# logs"
grep -q 'Accepted password for '"$C1"' from 127.0.0.1' "$W/sshd.log"; check "sshd logs the accepted login with its source" "$?"
! grep -q -F "$PW" "$W/sshd.log" "$W/helper.log"; check "the password is in no log" "$?"
! grep -q -F "$HASH" "$W/sshd.log" "$W/helper.log"; check "the hash is in no log" "$?"

# ---- 4. sessions are capped at 5 ----------------------------------------------------------------------------
echo "# session cap"
# A connection is one `sshd: USER [priv]` process (`sshd-session:` in some builds), whichever protocol. Held open by a reader that waits.
conns() { pgrep -c -f "^sshd(-session)?: $1 \\[priv\\]" 2>/dev/null || true; }
hold_sftp() { SSH_ASKPASS="$W/askpass" SSH_ASKPASS_REQUIRE=force DISPLAY=none setsid sftp -P $PORT "${SSHOPTS[@]:2}" -o BindAddress=127.0.0.1 "$S1@127.0.0.1" < <(sleep 40; echo bye) >/dev/null 2>&1 & }
hold_scp() { SSH_ASKPASS="$W/askpass" SSH_ASKPASS_REQUIRE=force DISPLAY=none setsid scp -O -l 200 -P $PORT "${SSHOPTS[@]:2}" -o BindAddress=127.0.0.1 "$C1@127.0.0.1:firmware.tgz" "$W/slow.out" </dev/null >/dev/null 2>&1 & }
for i in 1 2 3 4 5 6 7; do hold_sftp; sleep 0.7; done
sleep 3
before=$(conns "$S1"); before=${before:-0}
((before >= 6)); check "the cap test is real: $before SFTP connections were open before the helper looked (needs 6 or more)" "$?"
"$W/grants.sh" once 2>"$W/helper.log"
sleep 1
n=$(conns "$S1"); n=${n:-0}
((n == 5)); check "SFTP: exactly 5 connections stay on one grant, the newest go (found $n of $before)" "$?"
pkill -KILL -u "$S1" 2>/dev/null; pkill -KILL -f "^sshd(-session)?: $S1 " 2>/dev/null; sleep 1
for i in 1 2 3 4 5 6 7; do hold_scp; sleep 0.7; done
sleep 3
before=$(conns "$C1"); before=${before:-0}
((before >= 6)); check "SCP: $before connections were open before the helper looked (needs 6 or more)" "$?"
"$W/grants.sh" once 2>"$W/helper.log"
sleep 1
n=$(conns "$C1"); n=${n:-0}
((n == 5)); check "SCP: exactly 5 connections stay on one grant (found $n of $before)" "$?"
pkill -KILL -u "$C1" 2>/dev/null; pkill -KILL -f "^sshd(-session)?: $C1 " 2>/dev/null; pkill -f 'scp -O -l 200' 2>/dev/null; sleep 1

# ---- 5. a second grant ends: the spool file goes, mid-transfer ---------------------------------------------
echo "# ending a grant mid-transfer"
grant 01ARZ3NDEKTSV4RRFFQ69G5FC2 big.bin 127.0.0.1/32 $((NOW + 3600)) "$BIG"
S2=$SFTP_U; C2=$SCP_U
rm -f "$W/big.out"
( withpw scp -O -l 4000 -P $PORT "${SSHOPTS[@]:2}" -o BindAddress=127.0.0.1 "$C2@127.0.0.1:big.bin" "$W/big.out" >/dev/null 2>&1; echo $? >"$W/big.status" ) &
sleep 4
before=$(stat -c %s "$W/big.out" 2>/dev/null || echo 0)
((before > 0 && before < 120000000)); check "a transfer is under way (have $before bytes)" "$?"
rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FC2.grant"
"$W/grants.sh" once 2>"$W/helper.log"
sleep 2
after=$(stat -c %s "$W/big.out" 2>/dev/null || echo 0)
sleep 2
final=$(stat -c %s "$W/big.out" 2>/dev/null || echo 0)
[[ $after == "$final" ]] && ((final < 120000000)); check "Done kills the live session: the transfer stops short ($final of 120000000)" "$?"
status=$(cat "$W/big.status" 2>/dev/null || echo running)
[[ $status != 0 ]]; check "the client sees the transfer fail" "$?" "$status"
getent passwd "$C2" >/dev/null; check "the account is gone after Done" "$((! $?))"
[[ ! -e $W/sftp/$S2 && ! -e $W/scp/$C2 ]]; check "its files are gone after Done" "$?"
scp_get 127.0.0.1 "$C2" big.bin "$W/again" >/dev/null 2>&1; check "a login after Done is refused" "$((! $?))"

# ---- 6. expiry by time, with the spool file still there ---------------------------------------------------
echo "# expiry"
grant 01ARZ3NDEKTSV4RRFFQ69G5FC3 firmware.tgz 127.0.0.1/32 $(($(date +%s) + 12))
C3=$SCP_U
rm -f "$W/out"; scp_get 127.0.0.1 "$C3" firmware.tgz "$W/out" >/dev/null 2>&1; cmp -s "$W/out" "$W/images/$IMG"; check "a grant works before it expires" "$?"
sleep 12
"$W/grants.sh" once 2>"$W/helper.log"
getent passwd "$C3" >/dev/null; check "an expired grant's account is removed" "$((! $?))"
rm -f "$W/out"; scp_get 127.0.0.1 "$C3" firmware.tgz "$W/out" >/dev/null 2>&1; check "an expired grant cannot log in" "$((! $?))"
grant 01ARZ3NDEKTSV4RRFFQ69G5FC4 firmware.tgz 127.0.0.1/32 $((NOW - 10))
[[ ! -e $W/confd/01ARZ3NDEKTSV4RRFFQ69G5FC4.conf ]]; check "a grant already past its time is not admitted" "$?"

# ---- 6b. what a grant is allowed until is decided once, at admission ----------------------------------------
echo "# admitted expiry"
later=$(($(date +%s) + 3600))
# (a) the spool file turned into garbage, then past the time: the grant still ends at its admitted time.
grant 01ARZ3NDEKTSV4RRFFQ69G5FD1 firmware.tgz 127.0.0.1/32 $(($(date +%s) + 8))
D1=$SCP_U
printf 'garbage\n' >"$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD1.grant"
"$W/grants.sh" once 2>"$W/helper.log"
getent passwd "$D1" >/dev/null; check "garbage written over an admitted grant does not end it early" "$?"
sleep 9
"$W/grants.sh" once 2>"$W/helper.log"
getent passwd "$D1" >/dev/null; check "and does not keep it either: it ends at its admitted time" "$((! $?))"
# (b) a FIFO put in the spool file's place cannot hang the helper, and cannot keep the grant.
grant 01ARZ3NDEKTSV4RRFFQ69G5FD2 firmware.tgz 127.0.0.1/32 $(($(date +%s) + 8))
D2=$SCP_U
rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD2.grant"; mkfifo "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD2.grant"
timeout 25 "$W/grants.sh" once 2>"$W/helper.log"; rc=$?
((rc != 124)); check "a FIFO in the spool does not hang the helper (exit $rc)" "$?"
getent passwd "$D2" >/dev/null; check "the grant under the FIFO is still live before its time" "$?"
sleep 9
timeout 25 "$W/grants.sh" once 2>"$W/helper.log"; rc=$?
((rc != 124)); check "still not hung after the grant's time (exit $rc)" "$?"
getent passwd "$D2" >/dev/null; check "the grant under the FIFO ended at its admitted time" "$((! $?))"
rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD2.grant"
# A new FIFO is refused as a new grant, and a good grant beside it is still admitted in the same pass.
mkfifo "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD3.grant"
grant 01ARZ3NDEKTSV4RRFFQ69G5FD4 firmware.tgz 127.0.0.1/32 $(($(date +%s) + 600))
[[ -e $W/confd/01ARZ3NDEKTSV4RRFFQ69G5FD4.conf ]]; check "a FIFO beside a good grant does not stop the good one" "$?"
[[ ! -e $W/confd/01ARZ3NDEKTSV4RRFFQ69G5FD3.conf ]]; check "a FIFO is never admitted as a grant" "$?"
rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD3.grant"
D4=$SCP_U
# A symlink to a FIFO, and a directory, in place of a grant.
mkfifo "$W/fifo2"; ln -s "$W/fifo2" "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD5.grant"; mkdir "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD6.grant"
timeout 25 "$W/grants.sh" once 2>"$W/helper.log"; rc=$?
((rc != 124)); check "a symlink to a FIFO and a directory in the spool do not hang the helper (exit $rc)" "$?"
rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD5.grant" "$W/fifo2"; rmdir "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD6.grant"
# (c) a LATER `expires` in the spool changes nothing, an EARLIER one ends it sooner.
cp "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD4.grant" "$W/d4.keep"
sed -i "s/^expires=.*/expires=$((later + 99999))/" "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD4.grant"
"$W/grants.sh" once 2>"$W/helper.log"
[[ $(sed -n 's/^expires=//p' "$W/confd/01ARZ3NDEKTSV4RRFFQ69G5FD4.state") == "$(sed -n 's/^expires=//p' "$W/d4.keep")" ]]; check "a later expires in the spool does not move the admitted end" "$?"
sed -i "s/^expires=.*/expires=$(($(date +%s) - 5))/" "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD4.grant"
"$W/grants.sh" once 2>"$W/helper.log"
getent passwd "$D4" >/dev/null; check "an earlier expires in the spool ends the grant sooner" "$((! $?))"
rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FD"*.grant "$W/d4.keep"

# ---- 6c. a container restart: wipe, then rebuild from the spool -------------------------------------------
echo "# restart"
grant 01ARZ3NDEKTSV4RRFFQ69G5FE1 firmware.tgz 127.0.0.1/32 $(($(date +%s) + 600))
E1=$SCP_U; E1S=$SFTP_U
grant 01ARZ3NDEKTSV4RRFFQ69G5FE2 firmware.tgz 127.0.0.1/32 $(($(date +%s) - 1))  # already over: never admitted
# What a restart leaves: the accounts (they live in the container's own files) without the helper's files.
rm -f "$W"/confd/*.conf "$W"/confd/*.users "$W"/confd/*.state
"$W/grants.sh" once 2>"$W/helper.log"
grep -q 'user exists' "$W/helper.log"; check "without the start-up reset, a restart strands the grants (the old behaviour: 'user exists')" "$?"
"$W/grants.sh" reset 2>"$W/helper.log"
getent passwd "$E1" >/dev/null; check "the start-up reset removes the accounts it made" "$((! $?))"
"$W/grants.sh" once 2>"$W/helper.log"
[[ -e $W/confd/01ARZ3NDEKTSV4RRFFQ69G5FE1.conf ]]; check "and the live grant is rebuilt from the spool" "$?"
sleep 1
rm -f "$W/out"; scp_get 127.0.0.1 "$E1" firmware.tgz "$W/out" >/dev/null 2>&1; cmp -s "$W/out" "$W/images/$IMG"; check "the rebuilt grant works with the same account and password" "$?"
[[ ! -e $W/confd/01ARZ3NDEKTSV4RRFFQ69G5FE2.conf ]]; check "a grant that ran out while the container was down is not rebuilt" "$?"
grep -q 'fathom-grants.sh reset' "$ENTRY"; check "the entrypoint runs the reset at start" "$?"
rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FE"*.grant; "$W/grants.sh" once 2>/dev/null

# ---- 6d. the log line, the port, and what the entrypoint does ----------------------------------------------
echo "# entrypoint pieces"
. "$LIB"
PROTO_DIR=$W/proto
printf 'scp' >"$PROTO_DIR/wabcdefghijkl"
real=$(fathom_annotate_line 'Accepted password for wabcdefghijkl from 10.0.0.5 port 4242 ssh2')
[[ $real == *'fathom-ssh: result=Accepted user=wabcdefghijkl protocol=scp source=10.0.0.5'* ]]; check "a real result line gets its protocol line" "$?"
forged=$(fathom_annotate_line 'Failed password for invalid user x Accepted password for wabcdefghijkl from 10.9.9.9 port 1 ssh2 from 203.0.113.7 port 4242 ssh2')
[[ $forged != *'fathom-ssh:'* ]]; check "a username that carries a whole result line makes no result line" "$?" "$forged"
forged=$(fathom_annotate_line 'Failed password for invalid user wabcdefghijkl from 10.9.9.9 port 1 ssh2 xx from 203.0.113.7 port 4242 ssh2')
[[ $forged != *'source=10.9.9.9'* ]]; check "nor does one that carries a source" "$?" "$forged"
forged=$(fathom_annotate_line 'sshd-session[12]: Accepted password for wabcdefghijkl from 10.9.9.9 port 1 ssh2')
[[ $forged != *'fathom-ssh:'* ]]; check "a line that does not start as sshd's own result does not count" "$?"
[[ $(fathom_port '') == 2222 && $(fathom_port 2999) == 2999 && $(fathom_port 65535) == 65535 ]]; check "the port defaults to 2222 and takes a number" "$?"
! fathom_port 80 >/dev/null 2>&1 && ! fathom_port 70000 >/dev/null 2>&1 && ! fathom_port '2222;x' >/dev/null 2>&1 && ! fathom_port abc >/dev/null 2>&1; check "a port that is not 1024 to 65535 is refused" "$?"
[[ $(sshd -T -p 2999 -f "$SSHD_CONFIG" -C user=x,host=h,addr=127.0.0.1 2>/dev/null | sed -n 's/^port //p' | head -n 1) == 2999 ]]; check "sshd -p wins over the config's Port" "$?"
grep -q -- '-p "\$PORT"' "$ENTRY"; check "the entrypoint starts sshd with that port" "$?"

# ---- 6e. one verified private copy, the ceiling, and a helper that cannot be left dead (review round 2) -------
echo "# round 2"
# B. The image is copied once and verified; both accounts get that copy; a swap afterwards changes nothing.
SWAP=01ARZ3NDEKTSV4RRFFQ69G5FS1.img
head -c 400000 /dev/urandom >"$W/images/$SWAP"; chmod 0444 "$W/images/$SWAP"
cp "$W/images/$SWAP" "$W/swap.orig"
SWAP_SHA=$(sha256sum <"$W/swap.orig" | cut -d' ' -f1)
grant 01ARZ3NDEKTSV4RRFFQ69G5FG1 swap.bin 127.0.0.1/32 $(($(date +%s) + 600)) "$SWAP"
G1S=$SFTP_U; G1C=$SCP_U
[[ -e $W/confd/01ARZ3NDEKTSV4RRFFQ69G5FG1.conf ]]; check "a grant for an image is admitted when the copy matches Fathom's hash" "$?"
[[ $(stat -c %i "$W/sftp/$G1S/swap.bin") == "$(stat -c %i "$W/scp/$G1C/swap.bin")" && ! -L $W/scp/$G1C/swap.bin ]]; check "both accounts are served the one private copy (same inode, no link to the shared volume)" "$?"
[[ $(stat -c %a "$W/store") == 700 && $(stat -c %u "$W/store/$SWAP_SHA.img") == 0 ]]; check "the store is root-only and its copy is root's" "$?"
rm -f "$W/images/$SWAP"; head -c 400000 /dev/urandom >"$W/images/$SWAP"
rm -f "$W/out"; scp_get 127.0.0.1 "$G1C" swap.bin "$W/out" >/dev/null 2>&1; cmp -s "$W/out" "$W/swap.orig"; check "an image swapped on the shared volume after admission changes what is served (nothing)" "$?"
rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FG1.grant"; "$W/grants.sh" once 2>/dev/null
[[ ! -e $W/store/$SWAP_SHA.img ]]; check "the store's copy goes when the last grant using it ends" "$?"
# The image on the volume is not what Fathom hashed: refused, nothing made.
printf 'x' >>"$W/images/$SWAP"
G=01ARZ3NDEKTSV4RRFFQ69G5FG2
good=$(printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nsha256=%s\nsize=%s\nfile=a.bin\nsources=127.0.0.1/32\nexpires=%s\n' "$G" "$(rand_user)" "$(rand_user)" "$HASH" "$SWAP" "$(printf '%064d' 7)" "$(stat -c %s "$W/images/$SWAP")" "$((NOW + 600))")
refused "an image that does not hash to Fathom's value" $G "$good\n"
grep -q 'does not match its hash' "$W/helper.log"; check "and says why" "$?"
[[ ! -e $W/store/$(printf '%064d' 7).img ]] && ! ls -A "$W/store" | grep -q "^\.copy"; check "and keeps no copy of it" "$?"
# A FIFO and a symlink in the image's place: no hang, no copy, refused.
rm -f "$W/images/$SWAP"; mkfifo "$W/images/$SWAP"
good=$(printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nsha256=%s\nsize=%s\nfile=a.bin\nsources=127.0.0.1/32\nexpires=%s\n' "$G" "$(rand_user)" "$(rand_user)" "$HASH" "$SWAP" "$SWAP_SHA" "400000" "$((NOW + 600))")
printf '%b' "$good\n" >"$W/spool/$G.grant"
FATHOM_COPY_SECONDS=8 timeout 30 "$W/grants.sh" once 2>"$W/helper.log"; rc=$?
((rc != 124)) && [[ ! -e $W/confd/$G.conf ]]; check "a FIFO where the image was neither hangs the helper nor is admitted (exit $rc)" "$?"
rm -f "$W/images/$SWAP" "$W/spool/$G.grant"; ln -s /etc/passwd "$W/images/$SWAP"
good=$(printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nsha256=%s\nsize=%s\nfile=a.bin\nsources=127.0.0.1/32\nexpires=%s\n' "$G" "$(rand_user)" "$(rand_user)" "$HASH" "$SWAP" "$(sha256sum </etc/passwd | cut -d' ' -f1)" "$(stat -c %s /etc/passwd)" "$((NOW + 600))")
refused "an image that is a symlink (even to a file whose hash is right)" $G "$good\n"
rm -f "$W/images/$SWAP"
# I. The ceiling: no grant is admitted for longer than a window can last (4 h + slack).
grant 01ARZ3NDEKTSV4RRFFQ69G5FH1 a.bin 127.0.0.1/32 $(($(date +%s) + 5 * 3600))
[[ ! -e $W/confd/01ARZ3NDEKTSV4RRFFQ69G5FH1.conf ]]; check "an expiry five hours off is refused" "$?"
grep -q 'further off than a window' "$W/helper.log"; check "and logged as such" "$?"
grant 01ARZ3NDEKTSV4RRFFQ69G5FH2 a.bin 127.0.0.1/32 $(($(date +%s) + 4 * 3600))
[[ -e $W/confd/01ARZ3NDEKTSV4RRFFQ69G5FH2.conf ]]; check "an expiry of four hours is admitted" "$?"
rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FH"*.grant; "$W/grants.sh" once 2>/dev/null
# F. sshd -e ends its lines with CR LF.
. "$LIB"
PROTO_DIR=$W/proto
printf 'sftp' >"$PROTO_DIR/wabcdefghijkl"
crlf=$(fathom_annotate_line $'Accepted password for wabcdefghijkl from 10.0.0.5 port 4242 ssh2\r')
[[ $crlf == *'fathom-ssh: result=Accepted user=wabcdefghijkl protocol=sftp source=10.0.0.5'* ]]; check "a CRLF-ended sshd line still gets its protocol line" "$?" "$crlf"
# E. The entrypoint exits, non-zero, when either process dies, and takes the other down with it.
fake=$W/fake; rm -rf "$fake"; mkdir -p "$fake"
sed -e "s#/usr/local/bin/fathom-grants.sh#$fake/grants#g" -e "s#/usr/sbin/sshd#$fake/sshd#g" \
    -e "s#/usr/local/lib/fathom-ssh-lib.sh#$LIB#" -e "s#/etc/ssh/hostkeys#$fake/hk#g" "$ENTRY" >"$fake/entry"
mkdir -p "$fake/hk"; ssh-keygen -q -t ed25519 -N '' -f "$fake/hk/ssh_host_ed25519_key"
# What the container looks like from inside, as /proc shows it (the real files cannot be bent for a test, so the
# entrypoint reads these two through FATHOM_PROC_STATUS and FATHOM_PROC_MOUNTINFO). The good ones are what compose.yaml
# gives: the four capabilities (0x400e0), no_new_privs, and the declared named volumes.
status_with() { # CapEff CapPrm CapBnd NoNewPrivs
  printf 'Name:\tentry\nCapInh:\t0000000000000000\nCapPrm:\t%s\nCapEff:\t%s\nCapBnd:\t%s\nCapAmb:\t0000000000000000\nNoNewPrivs:\t%s\nSeccomp:\t2\n' "$2" "$1" "$3" "$4"
}
HEX64=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
GOODCAP=00000000000400e0
mounts_good() {
  printf '%s\n' \
    '1 0 8:1 / / rw,relatime - overlay overlay rw,lowerdir=x' \
    '2 1 0:5 / /proc rw - proc proc rw' \
    '3 1 0:6 / /dev rw - tmpfs tmpfs rw' \
    '4 3 0:7 / /dev/pts rw - devpts devpts rw' \
    '14 3 0:15 / /dev/shm rw - tmpfs shm rw' \
    '15 3 0:16 / /dev/mqueue rw - mqueue mqueue rw' \
    '16 3 0:7 /0 /dev/console rw - devpts devpts rw' \
    '17 2 0:5 /bus /proc/bus ro - proc proc rw' \
    '18 2 0:6 /null /proc/kcore rw - devtmpfs devtmpfs rw' \
    '19 5 0:17 / /sys/firmware ro - tmpfs tmpfs ro' \
    '5 1 0:8 / /sys ro - sysfs sysfs ro' \
    '6 5 0:9 / /sys/fs/cgroup ro - cgroup2 cgroup rw' \
    '7 1 8:1 /var/lib/docker/containers/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/hostname /etc/hostname rw - ext4 /dev/sda1 rw' \
    '8 1 8:1 /var/lib/docker/containers/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/hosts /etc/hosts rw - ext4 /dev/sda1 rw' \
    '9 1 8:1 /var/lib/docker/containers/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/resolv.conf /etc/resolv.conf rw - ext4 /dev/sda1 rw' \
    '10 1 8:1 /var/lib/docker/volumes/fathom_ssh-spool/_data /spool ro - ext4 /dev/sda1 rw' \
    '11 1 8:1 /var/lib/docker/volumes/fathom_ssh-info/_data /run/fathom-info rw - ext4 /dev/sda1 rw' \
    '12 1 8:1 /var/lib/docker/volumes/fathom_ssh-hostkey/_data /etc/ssh/hostkeys rw - ext4 /dev/sda1 rw' \
    '13 1 8:1 /var/lib/docker/volumes/fathom_firmware/_data /srv/images ro - ext4 /dev/sda1 rw'
}
status_with $GOODCAP $GOODCAP $GOODCAP 1 >"$fake/status.good"; mounts_good >"$fake/mountinfo.good"
# The mount points are stat-ed under a prefix in the test (the real /etc/hosts is not the fixture's), and the
# entrypoint is not PID 1 here, so the test says what it would be.
mkdir -p "$fake/fsroot/etc" "$fake/fsroot/dev"; for f in hosts hostname resolv.conf; do echo 127.0.0.1 localhost >"$fake/fsroot/etc/$f"; done
export FATHOM_PROC_STATUS=$fake/status.good FATHOM_PROC_MOUNTINFO=$fake/mountinfo.good FATHOM_FS_PREFIX=$fake/fsroot FATHOM_SELF_PID=1
entry_dies() { # which: helper | sshd
  if [[ $1 != custom ]]; then
  printf '#!/bin/bash\n[[ $1 == loop ]] || exit 0\necho $$ >%s/helper.pid\n%s\n' "$fake" "$([[ $1 == helper ]] && echo 'sleep 1; exit 3' || echo 'exec sleep 60')" >"$fake/grants"
  printf '#!/bin/bash\necho $$ >%s/sshd.pid\n%s\n' "$fake" "$([[ $1 == sshd ]] && echo 'sleep 1; exit 4' || echo 'exec sleep 60')" >"$fake/sshd"
  chmod +x "$fake/grants" "$fake/sshd"
  fi
  rm -f "$fake"/*.pid
  FATHOM_HEARTBEAT_DIR=$fake/heart FATHOM_HEARTBEAT_MAX=${HB_MAX:-30} FATHOM_HEARTBEAT_EVERY=1 timeout ${ENTRY_TIMEOUT:-20} bash "$fake/entry" 2>"$fake/entry.log"; rc=$?
  sleep 0.5
  local hp sp; hp=$(cat "$fake/helper.pid" 2>/dev/null); sp=$(cat "$fake/sshd.pid" 2>/dev/null)
  entry_rc=$rc
  entry_left=0; for p in $hp $sp; do [[ -r /proc/$p/stat ]] && [[ $(awk '{print $3}' /proc/$p/stat) != Z ]] && { entry_left=1; kill "$p" 2>/dev/null; }; done
}
entry_dies helper
((entry_rc == 1 && entry_left == 0)); check "when the grants helper dies the container exits non-zero and sshd goes with it (exit $entry_rc, left $entry_left)" "$?" "$(cat "$fake/entry.log")"
entry_dies sshd
((entry_rc == 1 && entry_left == 0)); check "when sshd dies the container exits non-zero and the helper goes with it (exit $entry_rc, left $entry_left)" "$?" "$(cat "$fake/entry.log")"

# The container looks at itself first and refuses to start when it is not what compose.yaml describes (review round 7).
refuse_case() { # name, status file, mountinfo file, text the refusal must say
  rm -f "$fake"/*.pid
  FATHOM_PROC_STATUS=$2 FATHOM_PROC_MOUNTINFO=$3 FATHOM_HEARTBEAT_DIR=$fake/heart timeout 20 bash "$fake/entry" 2>"$fake/entry.log"; local rc=$?
  [[ $rc == 1 && ! -e $fake/helper.pid && ! -e $fake/sshd.pid ]] && grep -q 'refusing to start' "$fake/entry.log" && grep -qF -- "$4" "$fake/entry.log"
  check "refuses to start: $1 (exit $rc)" "$?" "$(cat "$fake/entry.log")"
}
ALLCAPS=ffffffffffffffff
status_with $ALLCAPS $ALLCAPS $ALLCAPS 1 >"$fake/status.priv"
refuse_case "a privileged container (every capability)" "$fake/status.priv" "$fake/mountinfo.good" "more privileged"
status_with 00000000000400e4 $GOODCAP $GOODCAP 1 >"$fake/status.dac"   # + DAC_READ_SEARCH (2) in the effective set
refuse_case "DAC_READ_SEARCH given back (effective set)" "$fake/status.dac" "$fake/mountinfo.good" "CapEff=00000000000400e4"
status_with $GOODCAP $GOODCAP 00000000002400e0 1 >"$fake/status.bnd"   # + SYS_ADMIN (21) in the bounding set
refuse_case "SYS_ADMIN left in the bounding set" "$fake/status.bnd" "$fake/mountinfo.good" "CapBnd="
status_with $GOODCAP $GOODCAP $GOODCAP 0 >"$fake/status.nnp"
refuse_case "no_new_privs off" "$fake/status.nnp" "$fake/mountinfo.good" "no_new_privs"
sed 's#/var/lib/docker/volumes/fathom_ssh-spool/_data /spool#/ /spool#' "$fake/mountinfo.good" >"$fake/mountinfo.hostroot"
refuse_case "the host's / mounted at /spool" "$fake/status.good" "$fake/mountinfo.hostroot" "/spool is not the volume fathom_ssh-spool"
sed 's#fathom_ssh-info/_data /run/fathom-info#fathom_keys/_data /run/fathom-info#' "$fake/mountinfo.good" >"$fake/mountinfo.keys"
refuse_case "the keys volume mounted as ssh-info" "$fake/status.good" "$fake/mountinfo.keys" "fathom_keys"
sed 's#fathom_firmware/_data /srv/images#fathom_firmware/_data /srv/images#; $a 20 1 8:1 /etc /host rw - ext4 /dev/sda1 rw' "$fake/mountinfo.good" >"$fake/mountinfo.extra"
refuse_case "an undeclared mount at /host" "$fake/status.good" "$fake/mountinfo.extra" "undeclared mount at /host"
sed '/ \/srv\/images /d' "$fake/mountinfo.good" >"$fake/mountinfo.missing"
refuse_case "a declared volume missing" "$fake/status.good" "$fake/mountinfo.missing" "not mounted"
sed 's#fathom_ssh-spool/_data /spool#fathom_firmware/_data /spool#' "$fake/mountinfo.good" >"$fake/mountinfo.swap"
refuse_case "the firmware volume mounted as the spool" "$fake/status.good" "$fake/mountinfo.swap" "fathom_firmware"
# Round 9: a standard mount POINT is not trusted by its name; what is mounted there must be what the kernel says.
mksock() { perl -MSocket -e 'socket(S, PF_UNIX, SOCK_STREAM, 0); bind(S, sockaddr_un($ARGV[0])) or die "bind: $!"' "$1"; }
mnt_swap() { # file, mount point, new root, new fstype, new source  (replaces that point's line)
  awk -v mp="$2" -v root="$3" -v ft="$4" -v src="$5" '$5 == mp {$4 = root; for (i = 7; i <= NF; i++) if ($i == "-") {$(i+1) = ft; $(i+2) = src}} {print}' "$fake/mountinfo.good" >"$1"
}
mnt_swap "$fake/mi.mq" /dev/mqueue /var/lib/docker/volumes/fathom_keys/_data ext4 /dev/sda1
refuse_case "the keys volume at /dev/mqueue" "$fake/status.good" "$fake/mi.mq" "/dev/mqueue is not mqueue"
mnt_swap "$fake/mi.pts" /dev/pts /var/lib/docker/volumes/fathom_keys/_data ext4 /dev/sda1
refuse_case "the keys volume at /dev/pts" "$fake/status.good" "$fake/mi.pts" "/dev/pts is not devpts"
mnt_swap "$fake/mi.cg" /sys/fs/cgroup / ext4 /dev/sda1
refuse_case "the host's / at /sys/fs/cgroup" "$fake/status.good" "$fake/mi.cg" "/sys/fs/cgroup is not cgroup2"
mnt_swap "$fake/mi.proc" /proc / ext4 /dev/sda1
refuse_case "the host's / at /proc" "$fake/status.good" "$fake/mi.proc" "/proc is not the kernel's proc"
mnt_swap "$fake/mi.sys" /sys / ext4 /dev/sda1
refuse_case "the host's / at /sys" "$fake/status.good" "$fake/mi.sys" "/sys is not the kernel's sysfs"
mnt_swap "$fake/mi.cons" /dev/console /docker.sock ext4 /dev/sda1
refuse_case "the Docker socket's mount at /dev/console" "$fake/status.good" "$fake/mi.cons" "/dev/console is not a pty"
mnt_swap "$fake/mi.mask" /proc/kcore /run/docker.sock tmpfs tmpfs
refuse_case "a tmpfs file (the Docker socket's) as a /proc mask" "$fake/status.good" "$fake/mi.mask" "not one of the kernel's masks"
mnt_swap "$fake/mi.shm" /dev/shm /srv tmpfs tmpfs
refuse_case "a tmpfs that is a subdirectory at /dev/shm" "$fake/status.good" "$fake/mi.shm" "/dev/shm is not a tmpfs of its own"
# /etc/hosts must be a small regular file: a socket, a directory, a big file and a link are refused. The same line
# in mountinfo (a bind from the container's own folder) is what Docker writes, so only the node tells.
for kind in socket dir big link blockdev; do
  rm -rf "$fake/fsroot/etc/hosts"
  case $kind in
    socket) mksock "$fake/fsroot/etc/hosts" ;;
    dir) mkdir "$fake/fsroot/etc/hosts" ;;
    big) head -c 70000 /dev/zero >"$fake/fsroot/etc/hosts" ;;
    link) ln -s /etc/passwd "$fake/fsroot/etc/hosts" ;;
    blockdev) mknod "$fake/fsroot/etc/hosts" b 7 0 2>/dev/null || { echo "SKIPPED /etc/hosts is a block device: this container cannot mknod (no CAP_MKNOD), so the case cannot be built; the socket, directory, big-file and link cases above and below still ran"; continue; } ;;
  esac
  case $kind in socket | blockdev) why="socket or a block device" ;; *) why="not a small regular file" ;; esac
  refuse_case "/etc/hosts is a $kind" "$fake/status.good" "$fake/mountinfo.good" "$why"
done
echo 127.0.0.1 localhost >"$fake/fsroot/etc/hosts" 2>/dev/null || { rm -f "$fake/fsroot/etc/hosts"; echo 127.0.0.1 localhost >"$fake/fsroot/etc/hosts"; }
# A host file bound at /etc/hostname (the source is not in the container's own folder): refused.
sed 's#/var/lib/docker/containers/'"$HEX64"'/hostname /etc/hostname#/etc/hostname /etc/hostname#' "$fake/mountinfo.good" >"$fake/mountinfo.hosthn"
refuse_case "the host's own /etc/hostname bound in" "$fake/status.good" "$fake/mountinfo.hosthn" "not Docker's own file"
sed 's#/var/lib/docker/containers/'"$HEX64"'/hosts /etc/hosts#/containers/short/hosts /etc/hosts#' "$fake/mountinfo.good" >"$fake/mountinfo.shorthash"
refuse_case "a source that is not <64 hex>/hosts" "$fake/status.good" "$fake/mountinfo.shorthash" "not Docker's own file"
# A socket as a declared volume's mount point, anywhere: refused too.
rm -rf "$fake/fsroot/srv"; mkdir -p "$fake/fsroot/srv"; mksock "$fake/fsroot/srv/images"
refuse_case "a socket at /srv/images" "$fake/status.good" "$fake/mountinfo.good" "socket or a block device"
rm -rf "$fake/fsroot/srv"
# --pid host: this would be some other process number.
FATHOM_SELF_PID=4242 refuse_case "not PID 1 (the pid namespace is shared)" "$fake/status.good" "$fake/mountinfo.good" "not PID 1"
# The mask is right for the real thing: in the CI container (the four capabilities, no_new_privs from the gate's
# `docker run`) the real /proc/self/status passes; on a host it is not run.
if [[ -z ${FATHOM_TEST_HOST:-} ]]; then
  ( . "$LIB"; FATHOM_PROC_MOUNTINFO=$fake/mountinfo.good fathom_selfcheck ) >"$fake/real.out" 2>&1; check "the real capabilities of this container pass the self-check (exactly the four)" "$?" "$(cat "$fake/real.out"; grep -E '^(Cap|NoNew)' /proc/self/status)"
fi

# ---- 6f. round 3: size and space, ends that never wait on a copy, a heartbeat, a first-seen expiry ----------
echo "# round 3"
# The size Fathom recorded is the limit: a different size is refused, and no more than one byte past it is read.
G=01ARZ3NDEKTSV4RRFFQ69G5FJ1
sized() { printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nsha256=%s\nsize=%s\nfile=a.bin\nsources=127.0.0.1/32\nexpires=%s\n' \
  "$G" "$(rand_user)" "$(rand_user)" "$HASH" "$IMG" "$(shaof "$IMG")" "$1" "$((NOW + 600))"; }
refused "an image larger than the size Fathom recorded" $G "$(sized $(($(sizeof "$IMG") - 1)))\n"
grep -q 'not the size Fathom recorded' "$W/helper.log"; check "and says it is the size" "$?" "$(tail -2 "$W/helper.log")"
refused "an image smaller than the size Fathom recorded" $G "$(sized $(($(sizeof "$IMG") + 1)))\n"
refused "a size that is not a number" $G "$(sized 12x)\n"
NEWI=01ARZ3NDEKTSV4RRFFQ69G5FU1.img; head -c 100000 /dev/urandom >"$W/images/$NEWI"; chmod 0444 "$W/images/$NEWI"
printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nsha256=%s\nsize=%s\nfile=a.bin\nsources=127.0.0.1/32\nexpires=%s\n' \
  "$G" "$(rand_user)" "$(rand_user)" "$HASH" "$NEWI" "$(shaof "$NEWI")" "$(sizeof "$NEWI")" "$((NOW + 600))" >"$W/spool/$G.grant"
FATHOM_FLOOR_BYTES=999999999999999 "$W/grants.sh" once 2>"$W/helper.log"
grep -q 'not enough free space' "$W/helper.log" && [[ ! -e $W/confd/$G.conf ]]; check "an image that would not fit in the free space is refused before it is copied" "$?" "$(tail -2 "$W/helper.log")"
rm -f "$W/spool/$G.grant"; "$W/grants.sh" once 2>/dev/null

# The heartbeat watchdog: a helper that is alive and silent takes the container down; one that beats does not.
fake=$W/fake; mkdir -p "$fake"
printf '#!/bin/bash\n[[ $1 == loop ]] || exit 0\nexec sleep 60\n' >"$fake/grants"
printf '#!/bin/bash\necho $$ >%s/sshd.pid\nexec sleep 60\n' "$fake" >"$fake/sshd"; chmod +x "$fake/grants" "$fake/sshd"
rm -rf "$fake/heart"; start=$SECONDS
HB_MAX=3 ENTRY_TIMEOUT=25 entry_dies custom
elapsed=$((SECONDS - start))
((entry_rc == 1 && elapsed < 15 && entry_left == 0)); check "a helper that is alive but silent for over the limit takes the container down (exit $entry_rc, ${elapsed}s)" "$?" "$(cat "$fake/entry.log")"
printf '#!/bin/bash\n[[ $1 == loop ]] || exit 0\nwhile :; do date +%%s >%s/heart/ends; date +%%s >%s/heart/starts; sleep 1; done\n' "$fake" "$fake" >"$fake/grants"
rm -rf "$fake/heart"; mkdir -p "$fake/heart"
HB_MAX=8 ENTRY_TIMEOUT=14 entry_dies custom
((entry_rc == 124)); check "a helper that keeps its heartbeat is left running (exit $entry_rc)" "$?" "$(cat "$fake/entry.log")"
pkill -f "$fake/grants" 2>/dev/null; pkill -f "$fake/sshd" 2>/dev/null; true

# Ends never wait on a copy. A large (6 GB) image, eight grants for it, and Done on another grant: access must end in
# seconds, not when the copy finishes. (The loop is the real `loop` mode; the other tests call `once`.)
BIG3=01ARZ3NDEKTSV4RRFFQ69G5FT1.img
truncate -s "${FATHOM_TEST_BIG:-6G}" "$W/images/$BIG3"; chmod 0444 "$W/images/$BIG3"
BIG3_SHA=$(shaof "$BIG3"); BIG3_SIZE=$(sizeof "$BIG3")
mkdir -p "$W/heart"; : >"$W/loop.log"
env -u FATHOM_COPY_WAIT "$W/grants.sh" loop 2>>"$W/loop.log" &
LOOP=$!
grant_nowait() { # id image sha size expires -> SFTP_U SCP_U
  SFTP_U=$(rand_user); SCP_U=$(rand_user)
  printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nsha256=%s\nsize=%s\nfile=big.bin\nsources=127.0.0.1/32\nexpires=%s\n' \
    "$1" "$SFTP_U" "$SCP_U" "$HASH" "$2" "$3" "$4" "$5" >"$W/spool/$1.grant"
}
DONE_ID=01ARZ3NDEKTSV4RRFFQ69G5FL0; EXP_ID=01ARZ3NDEKTSV4RRFFQ69G5FL9
grant_nowait $DONE_ID $IMG "$(shaof "$IMG")" "$(sizeof "$IMG")" $(($(date +%s) + 600)); DONE_U=$SCP_U
grant_nowait $EXP_ID $IMG "$(shaof "$IMG")" "$(sizeof "$IMG")" $(($(date +%s) + 12)); EXP_U=$SCP_U
for i in $(seq 1 30); do [[ -e $W/confd/$DONE_ID.users && -e $W/confd/$EXP_ID.users ]] && break; sleep 0.5; done
[[ -e $W/confd/$DONE_ID.users && -e $W/confd/$EXP_ID.users ]]; check "the loop admits two small grants" "$?" "$(tail -3 "$W/loop.log")"
FM1_EXP=$(($(date +%s) + 900))
for i in 1 2 3 4 5 6 7 8; do grant_nowait 01ARZ3NDEKTSV4RRFFQ69G5FM$i $BIG3 "$BIG3_SHA" "$BIG3_SIZE" $(($(date +%s) + 900)); done
sed -i "s/^expires=.*/expires=$FM1_EXP/" "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FM1.grant"
sleep 3
# While the copy runs, the spool file for grant 1 is rewritten with a much later expiry: it must not take.
sed -i "s/^expires=.*/expires=$((FM1_EXP + 9000))/" "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FM1.grant"
[[ -z $(ls "$W"/confd/01ARZ3NDEKTSV4RRFFQ69G5FM*.users 2>/dev/null) ]]; check "the copy is under way and none of the big grants is admitted yet" "$?"
[[ -e $W/store/.copy-$BIG3_SHA-${BIG3%.img} && ! -e $W/store/$BIG3_SHA.img ]]; check "one copy runs (not eight)" "$?"
t0=$SECONDS; rm -f "$W/spool/$DONE_ID.grant"
for i in $(seq 1 40); do getent passwd "$DONE_U" >/dev/null || break; sleep 0.25; done
took=$((SECONDS - t0))
getent passwd "$DONE_U" >/dev/null; check "Done ends a grant while a large image copy is running" "$((! $?))"
# THE BOUND, and why it is 10 s and not 5 (round 7 review item 4): what proves "an end never waits on a copy" is the
# NEXT check below, that the 3 GB copy was STILL RUNNING when the end took effect: a helper that waited for the copy
# could not pass it, at any speed. The time is only a guard against a gross slowdown. Measured on CI runners, with
# the same helper: 6 s (eac8cb37), 5 s (2d8d014f), 7 s (91524f02), against 0 s on a quiet machine: the runner is
# shared and the copy is writing 3 GB to its disk while this runs, so 5 s fails on a loaded runner with no fault in
# the helper. Waiting for the copy to finish takes minutes, so 10 s still fails that.
((took <= 10)); check "within 10 s, the copy of a 3 GB image still running (took ${took}s; a runner under load needs a few seconds, a wait for the copy needs minutes)" "$?"
[[ ! -e $W/store/$BIG3_SHA.img ]]; check "and the copy was still running when it ended" "$?"
for i in $(seq 1 30); do getent passwd "$EXP_U" >/dev/null || break; sleep 0.5; done
getent passwd "$EXP_U" >/dev/null; check "an expiry is applied during the copy too" "$((! $?))"
[[ -e $W/heart/ends && -e $W/heart/starts ]]; check "the two loops write their heartbeats" "$?"
for i in $(seq 1 120); do ((n = $(ls "$W"/confd/01ARZ3NDEKTSV4RRFFQ69G5FM*.users 2>/dev/null | wc -l))) ; ((n == 8)) && break; sleep 1; done
((n == 8)); check "when the copy finishes all eight grants are admitted from the one copy ($n of 8)" "$?" "$(tail -3 "$W/loop.log")"
fm1=$(sed -n 's/^expires=//p' "$W/confd/01ARZ3NDEKTSV4RRFFQ69G5FM1.state"); ((fm1 > 0 && fm1 <= FM1_EXP + 3)); check "an expiry raised in the spool while the copy ran is not taken: the first one seen stands" "$?"
kill "$LOOP" 2>/dev/null; sleep 1; pkill -P "$LOOP" 2>/dev/null
for i in 1 2 3 4 5 6 7 8; do rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FM$i.grant"; done
"$W/grants.sh" once 2>/dev/null
rm -f "$W/images/$BIG3"; rm -f -- "${W:?}/store/$BIG3_SHA.img"; true

# ---- 6g. round 4: the loop under 200 grants, the lock, the space ledger, a copy nobody wants ----------------
echo "# round 4"
start_loop() { : >"$W/loop.log"; env -u FATHOM_COPY_WAIT "$@" "$W/grants.sh" loop 2>>"$W/loop.log" & LOOP=$!; }
stop_loop() { kill "$LOOP" 2>/dev/null; sleep 1; pkill -P "$LOOP" 2>/dev/null; true; }
live_count() { ls "$W"/confd/*.users 2>/dev/null | wc -l; }
hb_age() { local v; v=$(cat "$W/heart/$1" 2>/dev/null || echo 0); echo $(($(date +%s) - v)); }
mkgrant() { # id image sha size expires file
  printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nsha256=%s\nsize=%s\nfile=%s\nsources=127.0.0.1/32\nexpires=%s\n' \
    "$1" "$(rand_user)" "$(rand_user)" "$HASH" "$2" "$3" "$4" "${6:-big.bin}" "$5" >"$W/spool/$1.grant"
}
ID_PREFIX=01ARZ3NDEKTSV4RRFFQ69G
# 200 grants, one image: the helper admits 64 and stays healthy (its heartbeats never go stale) the whole time.
IMG_SHA=$(shaof "$IMG"); IMG_SIZE=$(sizeof "$IMG")
mkdir -p "$W/heart"; rm -f "$W/heart/ends" "$W/heart/starts"
start_loop
for i in $(seq 1 200); do mkgrant "${ID_PREFIX}$(printf 'N%03d' "$i")" "$IMG" "$IMG_SHA" "$IMG_SIZE" $(($(date +%s) + 3000)); done
maxage=0; t0=$SECONDS
while ((SECONDS - t0 < 90)); do
  for h in ends starts; do a=$(hb_age $h); ((a > maxage)) && maxage=$a; done
  (($(live_count) >= 64)) && ((SECONDS - t0 > 20)) && break
  sleep 0.5
done
sleep 5; for h in ends starts; do a=$(hb_age $h); ((a > maxage)) && maxage=$a; done
n=$(live_count)
((n == 64)); check "200 grants: exactly 64 are live ($n) and no more (the cap)" "$?" "$(tail -3 "$W/loop.log")"
((maxage <= 8)); check "200 grants: no heartbeat was ever more than 8 s old (max ${maxage}s), so the watchdog would not have fired" "$?"
stop_loop
for i in $(seq 1 200); do rm -f "$W/spool/${ID_PREFIX}$(printf 'N%03d' "$i").grant"; done
"$W/grants.sh" once 2>/dev/null; rm -f "$W/proto"/.refused-* "$W"/info/grant-*.status

# The lock: the sweep waits while another process holds it (an admission is under way), then sweeps.
FAKE=$(printf '%064d' 5); printf 'x' >"$W/store/$FAKE.img"
grant 01ARZ3NDEKTSV4RRFFQ69G5FQ1 firmware.tgz 127.0.0.1/32 $(($(date +%s) + 600)); LK=$SCP_U
rm -f "$W/spool/01ARZ3NDEKTSV4RRFFQ69G5FQ1.grant"
flock -x "$W/confd/.lock" sleep 5 & HOLD=$!
sleep 0.5
"$W/grants.sh" ends 2>/dev/null &
ENDS=$!
sleep 2
[[ -e $W/store/$FAKE.img ]]; check "while the lock is held the sweep waits: the store is not swept under an admission" "$?"
wait "$HOLD" "$ENDS" 2>/dev/null
[[ ! -e $W/store/$FAKE.img ]] && ! getent passwd "$LK" >/dev/null; check "and when it is released the end goes through and the sweep follows" "$?"
# Stress: Done on one grant while another for the same image is being admitted, again and again.
start_loop
prev=01ARZ3NDEKTSV4RRFFQ69G5FR0; mkgrant $prev "$IMG" "$IMG_SHA" "$IMG_SIZE" $(($(date +%s) + 600))
for i in $(seq 1 100); do [[ -e $W/confd/$prev.users ]] && break; sleep 0.2; done
okrounds=0
for k in $(seq 1 25); do
  cur=${ID_PREFIX}$(printf 'R%03d' "$k")
  mkgrant $cur "$IMG" "$IMG_SHA" "$IMG_SIZE" $(($(date +%s) + 600))
  rm -f "$W/spool/$prev.grant"
  for i in $(seq 1 60); do [[ -e $W/confd/$cur.conf ]] && break; sleep 0.25; done
  [[ -e $W/confd/$cur.conf ]] && okrounds=$((okrounds + 1))
  prev=$cur
done
rm -f "$W/spool/$prev.grant"; sleep 3; stop_loop
((okrounds == 25)) && ! grep -q 'link failed' "$W/loop.log"; check "25 rounds of Done-on-A while B is admitted: every B is admitted, no link failed ($okrounds of 25)" "$?" "$(grep -c 'refused' "$W/loop.log") refusals"
"$W/grants.sh" once 2>/dev/null; rm -f "$W/proto"/.refused-* "$W"/info/grant-*.status

# What the helper tells Fathom about a grant it could not make; and it goes when the grant does.
ST=01ARZ3NDEKTSV4RRFFQ69G5FS9
mkgrant $ST "$IMG" "$IMG_SHA" "$((IMG_SIZE + 1))" $(($(date +%s) + 600)) a.bin
"$W/grants.sh" once 2>/dev/null
grep -qx 'failed: image is not the size Fathom recorded' "$W/info/grant-$ST.status"; check "a refused grant leaves a one-line failed status for Fathom's list" "$?" "$(cat "$W/info/grant-$ST.status" 2>/dev/null)"
rm -f "$W/spool/$ST.grant"; "$W/grants.sh" once 2>/dev/null
[[ ! -e $W/info/grant-$ST.status ]]; check "and the status goes when the spool file does" "$?"

# The store cap, and a floor of free space with ONE ledger: two images that fit alone but not together.
CAPG=01ARZ3NDEKTSV4RRFFQ69G5FS8
CAPI=01ARZ3NDEKTSV4RRFFQ69G5CAP.img; head -c 3000000 /dev/urandom >"$W/images/$CAPI"; chmod 0444 "$W/images/$CAPI"
mkgrant $CAPG "$CAPI" "$(shaof "$CAPI")" "$(sizeof "$CAPI")" $(($(date +%s) + 600)) a.bin
FATHOM_STORE_MAX_BYTES=1000000 "$W/grants.sh" once 2>"$W/helper.log"
grep -q 'the image store is full' "$W/helper.log" && [[ ! -e $W/confd/$CAPG.conf ]]; check "an image bigger than the store's cap is refused" "$?" "$(tail -2 "$W/helper.log")"
rm -f "$W/spool/$CAPG.grant"; "$W/grants.sh" once 2>/dev/null; rm -f "$W/proto"/.refused-*
LA=01ARZ3NDEKTSV4RRFFQ69G5LAA.img; LB=01ARZ3NDEKTSV4RRFFQ69G5LBB.img
truncate -s 200M "$W/images/$LA"; truncate -s 200M "$W/images/$LB"; printf 'A' | dd of="$W/images/$LA" conv=notrunc status=none; printf 'B' | dd of="$W/images/$LB" conv=notrunc status=none
chmod 0444 "$W/images/$LA" "$W/images/$LB"
avail0=$(df --output=avail -B1 "$W" | tail -n 1 | tr -d ' ')
floor=$((avail0 - 300 * 1048576))
start_loop FATHOM_FLOOR_BYTES=$floor
GA=01ARZ3NDEKTSV4RRFFQ69G5LC1; GB=01ARZ3NDEKTSV4RRFFQ69G5LC2
mkgrant $GA "$LA" "$(shaof "$LA")" "$(sizeof "$LA")" $(($(date +%s) + 600)) a.bin
mkgrant $GB "$LB" "$(shaof "$LB")" "$(sizeof "$LB")" $(($(date +%s) + 600)) a.bin
minavail=$avail0; t0=$SECONDS
while ((SECONDS - t0 < 60)); do
  a=$(df --output=avail -B1 "$W" | tail -n 1 | tr -d ' '); ((a < minavail)) && minavail=$a
  [[ -e $W/info/grant-$GA.status || -e $W/info/grant-$GB.status ]] && [[ -e $W/confd/$GA.users || -e $W/confd/$GB.users ]] && break
  sleep 0.1
done
sleep 1; stop_loop
admitted=0; [[ -e $W/confd/$GA.users ]] && admitted=$((admitted + 1)); [[ -e $W/confd/$GB.users ]] && admitted=$((admitted + 1))
((admitted == 1)); check "two 200 MB images that fit alone but not together: exactly one is admitted ($admitted)" "$?" "$(tail -3 "$W/loop.log")"
grep -qh 'failed: not enough free space for the image' "$W"/info/grant-$GA.status "$W"/info/grant-$GB.status 2>/dev/null; check "and the other is refused, as failed, for lack of space" "$?"
((minavail >= floor - 20 * 1048576)); check "and the disk never went below the floor (low point $(((minavail - floor) / 1048576)) MB over it)" "$?"
rm -f "$W/spool/$GA.grant" "$W/spool/$GB.grant" "$W/images/$LA" "$W/images/$LB"; "$W/grants.sh" once 2>/dev/null; rm -f "$W/proto"/.refused-*

# Done in the middle of a copy: the copy is stopped and its partial file removed (not left to run to the end).
KB=01ARZ3NDEKTSV4RRFFQ69G5LDD.img; truncate -s 6G "$W/images/$KB"; chmod 0444 "$W/images/$KB"
KG=01ARZ3NDEKTSV4RRFFQ69G5LE1
start_loop
mkgrant $KG "$KB" "$(shaof "$KB")" "$(sizeof "$KB")" $(($(date +%s) + 600))
sleep 3
ls "$W"/store/.copy-* >/dev/null 2>&1; check "the copy of a big image is running" "$?"
rm -f "$W/spool/$KG.grant"
gone=1; for i in $(seq 1 10); do
  if ! ls "$W"/store/.copy-* "$W"/store/.pid-* >/dev/null 2>&1 && ! pgrep -f "dd if=$W/images/$KB" >/dev/null; then gone=0; break; fi
  sleep 0.5
done
check "Done mid-copy: the copy is stopped and its partial file removed within 5 s (a 6 GB copy takes much longer)" "$gone" "$(ls -la "$W"/store 2>&1 | tail -3)"
stop_loop; rm -f "$W/images/$KB" "$W/proto"/.refused-*

# Round 6, item 4: Done mid-copy stops the copy even when an EXPIRED spool file still names the same image
# (references are counted by what the live grants say, not by files).
KC=01ARZ3NDEKTSV4RRFFQ69G5LFF.img; truncate -s 6G "$W/images/$KC"; chmod 0444 "$W/images/$KC"
KCSHA=$(shaof "$KC"); KCSIZE=$(sizeof "$KC")
EXPIRED=01ARZ3NDEKTSV4RRFFQ69G5LX0; LIVEG=01ARZ3NDEKTSV4RRFFQ69G5LX1
start_loop
mkgrant $EXPIRED "$KC" "$KCSHA" "$KCSIZE" $(($(date +%s) - 60))
mkgrant $LIVEG "$KC" "$KCSHA" "$KCSIZE" $(($(date +%s) + 600))
sleep 3
ls "$W"/store/.copy-* >/dev/null 2>&1; check "the copy of the image is running (one live grant, one expired file)" "$?"
rm -f "$W/spool/$LIVEG.grant"
gone=1; for i in $(seq 1 10); do
  if ! ls "$W"/store/.copy-* "$W"/store/.pid-* >/dev/null 2>&1 && ! pgrep -f "dd if=$W/images/$KC" >/dev/null; then gone=0; break; fi
  sleep 0.5
done
[[ -e $W/spool/$EXPIRED.grant ]]; check "the expired file is still in the spool" "$?"
check "Done stops the copy within 5 s although an expired file names the same image" "$gone" "$(ls -la "$W"/store 2>&1 | tail -3)"
stop_loop; rm -f "$W/spool/$EXPIRED.grant" "$W/proto"/.refused-*

# Round 6, item 5: Done while the copy is HASHING stops sha256sum too: it must not be left holding the deleted copy.
# `sha256sum` here is a stub that waits 30 s before the real one, so the hash is under way for long enough to see
# (a real hash of a big sparse file can end inside the 5 s the check allows, and show nothing).
STUB=$W/stubs; mkdir -p "$STUB"
printf '#!/bin/sh\nsleep 30\nexec /usr/bin/sha256sum "$@"\n' >"$STUB/sha256sum"; chmod 0755 "$STUB/sha256sum"
KH=01ARZ3NDEKTSV4RRFFQ69G5LGG.img; head -c 1000000 /dev/urandom >"$W/images/$KH"; chmod 0444 "$W/images/$KH"
KHSHA=$(shaof "$KH"); KHSIZE=$(sizeof "$KH")
start_loop PATH="$STUB:$PATH"
mkgrant $LIVEG "$KH" "$KHSHA" "$KHSIZE" $(($(date +%s) + 600))
hashing=1; for i in $(seq 1 60); do pgrep -x sha256sum >/dev/null && { hashing=0; break; }; sleep 0.5; done
check "the copy reached its hash" "$hashing"
rm -f "$W/spool/$LIVEG.grant"
gone=1; for i in $(seq 1 10); do
  if ! pgrep -x sha256sum >/dev/null && ! pgrep -f "sleep 30" >/dev/null && ! ls "$W"/store/.copy-* "$W"/store/.pid-* >/dev/null 2>&1; then gone=0; break; fi
  sleep 0.5
done
check "Done while hashing: sha256sum is gone within 5 s too (nothing left holding the deleted copy)" "$gone" "$(pgrep -a sha256sum 2>&1 | head -3)"
pkill -x sha256sum 2>/dev/null; pkill -f "sleep 30" 2>/dev/null; stop_loop; rm -f "$W/images/$KC" "$W/images/$KH" "$STUB/sha256sum" "$W/proto"/.refused-*

# Round 6, item 7: a tool that hangs while the lock is held is cut off, so it cannot hold up every other admission.
# A tool that ignores the polite stop (SIGTERM) as well: only `timeout -k` ends it.
printf '#!/bin/sh\ntrap "" TERM\nwhile :; do sleep 1; done\n' >"$STUB/useradd"; chmod 0755 "$STUB/useradd"
HG=01ARZ3NDEKTSV4RRFFQ69G5LY1
mkgrant $HG "$IMG" "$IMG_SHA" "$IMG_SIZE" $(($(date +%s) + 600)) a.bin
t0=$SECONDS
PATH="$STUB:$PATH" FATHOM_TOOL_SECONDS=2 timeout 40 "$W/grants.sh" once 2>"$W/helper.log"
((SECONDS - t0 < 20)); check "a hung useradd is cut off by its time limit (took $((SECONDS - t0)) s; uncut it waits a minute or more)" "$?" "$(tail -3 "$W/helper.log")"
[[ ! -e $W/confd/$HG.users ]]; check "and that grant is refused, not half made" "$?"
rm -f "$W/spool/$HG.grant"; pkill -f "$STUB/useradd" 2>/dev/null; rm -f "$STUB/useradd"; pkill -x sleep 2>/dev/null || true
printf '#!/bin/sh\nexec sleep 60\n' >"$STUB/sshd"; chmod 0755 "$STUB/sshd"
mkgrant $HG "$IMG" "$IMG_SHA" "$IMG_SIZE" $(($(date +%s) + 600)) a.bin
t0=$SECONDS
PATH="$STUB:$PATH" FATHOM_TOOL_SECONDS=2 FATHOM_NO_RELOAD=1 "$W/grants.sh" once 2>"$W/helper.log"
((SECONDS - t0 < 20)); check "a hung sshd -t is cut off by its time limit (took $((SECONDS - t0)) s; uncut it waits a minute or more)" "$?" "$(tail -3 "$W/helper.log")"
rm -f "$W/spool/$HG.grant" "$STUB/sshd"; PATH="$PATH" "$W/grants.sh" once 2>/dev/null; rm -f "$W/proto"/.refused-*

# ---- 7. other grants are untouched, and the config stays valid ----------------------------------------------
rm -f "$W/out"; sftp_run 127.0.0.1 "$S1" "get firmware.tgz $W/out\n" >/dev/null 2>&1
cmp -s "$W/out" "$W/images/$IMG"; check "the first grant still works after the others ended" "$?"
sshd -t -f "$SSHD_CONFIG" && ok "sshd -t passes at the end" || bad "sshd -t at the end"

# First-seen expiry: kept across a restart (the start-up reset), and a later one never replaces it.
FS=01ARZ3NDEKTSV4RRFFQ69G5FK1
first=$(($(date +%s) + 900))
grant $FS firmware.tgz 127.0.0.1/32 $first
FSU=$SCP_U
sed -i "s/^expires=.*/expires=$((first + 3000))/" "$W/spool/$FS.grant"
"$W/grants.sh" reset 2>/dev/null
"$W/grants.sh" once 2>"$W/helper.log"
[[ $(sed -n 's/^expires=//p' "$W/confd/$FS.state") == "$first" ]]; check "a restart keeps the first expiry the helper saw, whatever the spool now says" "$?" "$(cat "$W/confd/$FS.state" 2>/dev/null)"
grep -q 'keeping the first' "$W/helper.log"; check "and says so" "$?"
rm -f "$W/spool/$FS.grant"; "$W/grants.sh" once 2>/dev/null

echo
echo "passed $PASS, failed $FAIL"
((FAIL == 0))
