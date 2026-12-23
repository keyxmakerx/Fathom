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

# ---- What this container actually is (review rounds 7 to 9) ---------------------------------------------------
# This is a guard against MISCONFIGURATION and careless commits: a compose file edited by mistake, an override
# dropped in, a volume pointed at the wrong place. It is not a defence against an operator who edits their own
# compose file or runs their own container: whoever controls the host can always weaken it, and nothing here
# claims otherwise. The container looks at itself and refuses to start unless it is what compose.yaml says it is.
# The checks read /proc (and stat the mount points); the paths can be moved by the TESTS only through the variables
# named below. compose.yaml's environment for this service is held by the gate to two names, so none of them can
# be set from there; an operator who sets them some other way is the operator editing their own container.
#   1. Capabilities: the effective, permitted and bounding sets hold nothing but KILL (5), SETGID (6),
#      SETUID (7) and SYS_CHROOT (18). A privileged container holds them all.
#   2. no_new_privs is on (compose: security_opt no-new-privileges:true).
#   3. This is PID 1 of its own pid namespace (so not `--pid host`, nor another container's namespace).
#   4. Mounts. A mount POINT is never trusted by its name alone: each standard one must also be what the kernel
#      says it is (proc is proc, /dev/mqueue is mqueue, /dev/pts is devpts, /sys/fs/cgroup is cgroup2 and read-only,
#      /sys is sysfs, /dev and /dev/shm are tmpfs, the masks under /proc and /sys are the kernel's own or empty
#      tmpfs), Docker's /etc/hosts, hostname and resolv.conf must be small regular files that Docker made (source /containers/<64 hex>/<name>), no mount point anywhere may
#      be a socket or a block device (the Docker socket is one), and each of the four declared volumes must be the
#      named volume of that name (never the host's `/`, never another volume such as the keys).
# Sources (read 2026-12-22): proc_pid_status(5), man-pages 6.20 (2026-02-08): "CapInh, CapPrm, CapEff: Masks
# (expressed in hexadecimal) of capabilities enabled in inheritable, permitted, and effective sets", "CapBnd:
# Capability bounding set", "NoNewPrivs: Value of the no_new_privs bit (since Linux 4.10)"; proc_pid_mountinfo(5),
# man-pages 6.20: fields "mount ID, parent ID, major:minor, root, mount point, mount options, optional fields,
# separator, filesystem type, mount source, super options"; capabilities(7), man-pages 6.20 (2026-09-17), for what
# the four do; the numbers KILL 5, SETGID 6, SETUID 7, SYS_CHROOT 18 (and DAC_READ_SEARCH 2, SYS_ADMIN 21) are
# the #defines in the kernel's include/uapi/linux/capability.h (read 2026-12-22); Docker's docs, "Volumes"
# (docs.docker.com/engine/storage/volumes, read 2026-12-22): a named volume's data is at
# /var/lib/docker/volumes/<name>/_data, which is what the `root` field of its mountinfo line shows. compose.yaml
# names the volumes fathom_<name>. The filesystem names (proc, sysfs, tmpfs, devpts, mqueue, cgroup2) are the
# ones the kernel prints in the field after the separator of mountinfo (proc_pid_mountinfo(5)); which of them
# Docker mounts where is from Docker's documented container layout and checked against a running container
# (2026-12-22, see the fixtures in test/inside.sh). A runtime that lays its mounts out differently (cgroup v1,
# rootless, Podman) is refused until its layout is added here: failing closed is the point.
FATHOM_CAP_MASK=$(((1 << 5) | (1 << 6) | (1 << 7) | (1 << 18)))

# Why this container is not the one compose.yaml describes, on stdout; non-zero if it is not.
# Test hooks: FATHOM_PROC_STATUS, FATHOM_PROC_MOUNTINFO, FATHOM_FS_PREFIX (put in front of a mount point to stat
# it) and FATHOM_SELF_PID (stands in for $$).
fathom_selfcheck() {
  local status=${FATHOM_PROC_STATUS:-/proc/self/status} mounts=${FATHOM_PROC_MOUNTINFO:-/proc/self/mountinfo}
  local prefix=${FATHOM_FS_PREFIX:-} selfpid=${FATHOM_SELF_PID:-$$}
  local field hex nnp root mp fstype src opts mp_seen declared why path size
  for field in CapEff CapPrm CapBnd; do
    hex=$(awk -v f="$field:" '$1 == f {print $2}' "$status" 2>/dev/null)
    [[ $hex =~ ^[0-9a-fA-F]{1,16}$ ]] || { echo "cannot read $field from $status"; return 1; }
    if (((16#$hex) & ~FATHOM_CAP_MASK)); then
      echo "the container holds capabilities beyond SETUID, SETGID, SYS_CHROOT and KILL ($field=$hex): it is more privileged than compose.yaml says"
      return 1
    fi
  done
  nnp=$(awk '$1 == "NoNewPrivs:" {print $2}' "$status" 2>/dev/null)
  [[ $nnp == 1 ]] || { echo "no_new_privs is not set (NoNewPrivs=${nnp:-unreadable}): compose.yaml asks for no-new-privileges"; return 1; }
  [[ $selfpid == 1 ]] || { echo "this is process $selfpid, not PID 1 of its own pid namespace: the container shares a pid namespace (pid: host?)"; return 1; }
  declared=" /spool:ssh-spool /run/fathom-info:ssh-info /etc/ssh/hostkeys:ssh-hostkey /srv/images:firmware "
  mp_seen=" "
  [[ -r $mounts ]] || { echo "cannot read $mounts"; return 1; }
  while read -r root mp fstype src opts; do
    # The kernel escapes a space, tab, newline or backslash in a path as \040 \011 \012 \134.
    case $mp in *\\*) echo "a mount point with an escape in it: $mp"; return 1 ;; esac
    path=$prefix$mp
    if [[ -S $path || -b $path ]]; then
      echo "the mount at $mp is a socket or a block device (source $root): nothing of the host's may be mounted that way"
      return 1
    fi
    case $mp in
      /) ;;
      /proc)
        [[ $fstype == proc && $src == proc ]] || { echo "/proc is not the kernel's proc ($fstype $src)"; return 1; } ;;
      /proc/*)
        [[ $fstype == proc || ( ( $fstype == tmpfs || $fstype == devtmpfs ) && ( $root == / || $root == /null ) ) ]] || { echo "$mp is not one of the kernel's masks ($fstype, source $root)"; return 1; } ;;
      /sys)
        [[ $fstype == sysfs && ,$opts, == *,ro,* ]] || { echo "/sys is not the kernel's sysfs, read-only ($fstype $opts)"; return 1; } ;;
      /sys/fs/cgroup)
        [[ $fstype == cgroup2 && ,$opts, == *,ro,* ]] || { echo "/sys/fs/cgroup is not cgroup2, read-only ($fstype $opts, source $root): cgroup v1 hosts are refused"; return 1; } ;;
      /sys/*)
        [[ $fstype == sysfs || $fstype == cgroup2 || ( $fstype == tmpfs && $root == / ) ]] || { echo "$mp is not part of the kernel's sysfs ($fstype, source $root)"; return 1; } ;;
      /dev | /dev/shm)
        [[ $fstype == tmpfs && $root == / ]] || { echo "$mp is not a tmpfs of its own ($fstype, source $root)"; return 1; } ;;
      /dev/pts)
        [[ $fstype == devpts && $root == / ]] || { echo "/dev/pts is not devpts ($fstype, source $root)"; return 1; } ;;
      /dev/mqueue)
        [[ $fstype == mqueue && $root == / ]] || { echo "/dev/mqueue is not mqueue ($fstype, source $root)"; return 1; } ;;
      /dev/console)
        [[ $fstype == devpts && $root =~ ^/[0-9]+$ ]] || { echo "/dev/console is not a pty ($fstype, source $root)"; return 1; } ;;
      /etc/hosts | /etc/hostname | /etc/resolv.conf)
        # Docker's own files live in the container's folder: /var/lib/docker/containers/<64 hex>/<name>. A host file
        # bound here (the host's /etc/hosts, say) has another source.
        [[ $root =~ /containers/[0-9a-f]{64}/${mp##*/}$ ]] || { echo "$mp is not Docker's own file for this container (source $root)"; return 1; }
        size=$(stat -c %s "$path" 2>/dev/null || echo)
        [[ -f $path && ! -L $path && $size =~ ^[0-9]+$ ]] && ((size <= 65536)) || { echo "$mp is not a small regular file (source $root)"; return 1; } ;;
      /spool | /run/fathom-info | /etc/ssh/hostkeys | /srv/images)
        why=${declared#* "$mp":}
        why=${why%% *}
        # The named volume, by its name: `/var/lib/docker/volumes/fathom_<name>/_data`, whatever is above `volumes`.
        [[ $root =~ /volumes/fathom_${why}/_data$ ]] || { echo "$mp is not the volume fathom_$why (its source is $root): a host path or another volume was mounted there"; return 1; }
        mp_seen="$mp_seen$mp " ;;
      *) echo "an undeclared mount at $mp (source $root)"; return 1 ;;
    esac
  done < <(awk '{for (i = 7; i <= NF; i++) if ($i == "-") {print $4, $5, $(i + 1), $(i + 2), $6; break}}' "$mounts")
  for mp in /spool /run/fathom-info /etc/ssh/hostkeys /srv/images; do
    [[ $mp_seen == *" $mp "* ]] || { echo "the declared volume at $mp is not mounted"; return 1; }
  done
  return 0
}
