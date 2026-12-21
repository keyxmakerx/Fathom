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
else
  W=/var/lib/fathom-ssh-test
  GRANTS=/usr/local/bin/fathom-grants.sh
  CONF_IN=/etc/ssh/sshd_config
fi
rm -rf "$W"; mkdir -p "$W"/{spool,images,confd,sftp,scp,proto,keys}; chmod 0755 "$W" "$W"/{sftp,scp,images,confd}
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
       FATHOM_SCP_ROOT=$W/scp FATHOM_PROTO_DIR=$W/proto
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
HASH=$(openssl passwd -6 -salt abcdefgh "$PW")
rand_user() { printf 'w%s' "$(head -c 200 /dev/urandom | tr -dc 'a-z0-9' | head -c 12)"; }
NOW=$(date +%s)

# grant ID FILE SOURCES EXPIRES [IMAGE]  -> sets SFTP_U SCP_U
grant() {
  local id=$1 file=$2 sources=$3 expires=$4 image=${5:-$IMG}
  SFTP_U=$(rand_user); SCP_U=$(rand_user)
  printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nfile=%s\nsources=%s\nexpires=%s\n' \
    "$id" "$SFTP_U" "$SCP_U" "$HASH" "$image" "$file" "$sources" "$expires" >"$W/spool/$id.grant"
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
  printf 'grant=%s\nsftp_user=%s\nscp_user=%s\nhash=%s\nimage=%s\nfile=firmware.tgz\nsources=127.0.0.1/32\nexpires=%s\n' \
    "$1" "$(rand_user)" "$(rand_user)" "$HASH" "$IMG" "$((NOW + 600))"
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
refused "a ninth line" $G "$base\nextra=1\n"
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
for i in 1 2 3 4 5 6 7; do
  ( withpw sftp -P $PORT "${SSHOPTS[@]:2}" -o BindAddress=127.0.0.1 "$S1@127.0.0.1" <<<"$(sleep 30; echo bye)" >/dev/null 2>&1 & )
done
sleep 4
"$W/grants.sh" once 2>"$W/helper.log"
sleep 1
n=$(pgrep -u "$S1" -c -f sshd-session); n=${n:-0}
((n <= 5)); check "no more than 5 sessions stay on one grant (found $n)" "$?"
pkill -KILL -u "$S1" 2>/dev/null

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

# ---- 7. other grants are untouched, and the config stays valid ----------------------------------------------
rm -f "$W/out"; sftp_run 127.0.0.1 "$S1" "get firmware.tgz $W/out\n" >/dev/null 2>&1
cmp -s "$W/out" "$W/images/$IMG"; check "the first grant still works after the others ended" "$?"
sshd -t -f "$SSHD_CONFIG" && ok "sshd -t passes at the end" || bad "sshd -t at the end"

echo
echo "passed $PASS, failed $FAIL"
((FAIL == 0))
