"""ROOT-only, current-boot UI handoff over an existing SSH master; no passwords.

Render first (the default), then use --execute after reviewing fresh identities.
For a new binary the private userdata stage retains previous UI bytes. For
identical bytes the live inode stays in place and only a launch receipt goes
in RAM. Normal failure/signal traps restore the previous bindings before CONT.
SIGKILL, power loss and SSH loss cannot promise cleanup.
Process survival is not visual/application acceptance. No player/state/boot writes.
--ui-exe binds the freshly observed initial executable label. Retirement and
rollback bind the old PID/start/inode/bytes instead of guessing a renamed label.
--audio-helper/--art-decoder and their --*-sha256 options optionally bind
temporary executables for the candidate UI only; ROOT stages them separately.
Supply --old-audio-helper/--old-art-decoder plus their pins when those variables
are nonempty in the old UI. Rollback restores only these verified old bindings.
--ui-screen settings binds that exact second argument for the old UI only;
candidate and rollback launches still require the single argument mq_ui.
"""
import argparse
import gzip
import hashlib
import os
from pathlib import Path
import re
import shlex
import stat
import subprocess


REMOTE = r'''
set -u
umask 077
PATH=/opt/diskos/bin:/usr/data:/usr/bin:/bin
export PATH
LD_LIBRARY_PATH=/usr/lib:/usr/lib/pulseaudio/:/usr/data/lib:/usr/data/lib/ffmpeg
export LD_LIBRARY_PATH
live=/usr/data/mq_ui
stopped=0 swapped=0 launched=0 success=0 abort=0 ram_stage=0
uploaded=0 backup_started=0 receipt_tested=0
receipt=verify-launch-receipt-0000000000-0000000000
new_pid=0 new_start=0 new_inode=0
ui_screen=${ui_screen:-}
fail() { echo "ui_hotreplace failure=$1"; exit 1; }
sha() { sha256sum "$1" | cut -d' ' -f1; }
inode() { set -- $(ls -Lid "$1" 2>/dev/null); [ "$#" -gt 0 ] && printf '%s' "$1"; }
proc_start() {
    IFS= read -r row < "/proc/$1/stat" 2>/dev/null || return 1
    row=${row##*) }; set -- $row
    [ "$#" -ge 20 ] || return 1
    shift 19; printf '%s' "$1"
}
proc_state() {
    IFS= read -r row < "/proc/$1/stat" 2>/dev/null || return 1
    row=${row##*) }; printf '%s' "${row%% *}"
}
same_pid() { [ "$(proc_start "$1")" = "$2" ]; }
alive() {
    same_pid "$1" "$2" &&
    case "$(proc_state "$1")" in Z|X|'') false;; *) true;; esac
}
watcher() {
    same_pid "$watch_pid" "$watch_start" &&
    [ "$(readlink /proc/$watch_pid/exe)" = /bin/busybox ] &&
    [ "$(cat /proc/$watch_pid/comm)" = fiio_init.sh ] &&
    [ "$(tr '\000' '\n' < /proc/$watch_pid/cmdline)" = "$(printf '/bin/sh\n/usr/project/fiio_init.sh')" ]
}
ui_identity() {
    same_pid "$1" "$2" &&
    [ "$(inode /proc/$1/exe)" = "$3" ] &&
    [ "$(sha /proc/$1/exe)" = "$4" ] &&
    ui_arguments "$1" "$5" &&
    same_pid "$1" "$2" &&
    [ "$(inode /proc/$1/exe)" = "$3" ] &&
    case "$(proc_state "$1")" in Z|X|T|t|'') false;; *) true;; esac
}
ui_arguments() {
    # Compare the complete NUL-separated argv; no ignored trailing empty arguments.
    case "$2" in
        '') printf 'mq_ui\000' | cmp /proc/$1/cmdline - >/dev/null 2>&1;;
        settings) printf 'mq_ui\000settings\000' | cmp /proc/$1/cmdline - >/dev/null 2>&1;;
        *) return 1;;
    esac
}
ui() { ui_identity "$1" "$2" "$3" "$4" ''; }
old_ui() { ui_identity "$ui_pid" "$ui_start" "$old_inode" "$old_sha" "$ui_screen"; }
ui_live() {
    ui "$1" "$2" "$3" "$4" &&
    [ "$(readlink /proc/$1/exe)" = "$live" ] &&
    [ "$(inode "$live")" = "$3" ]
}
regular() {
    [ -f "$1" ] && [ ! -L "$1" ] || return 1
    set -- $(ls -ldn "$1")
    [ "$1" = -rwxr-xr-x ] && [ "$2" = 1 ] && [ "$3" = 0 ] && [ "$4" = 0 ]
}
same_live() {
    [ "$new_sha" = "$old_sha" ] && regular "$live" &&
    [ "$(inode "$live")" = "$old_inode" ] && [ "$(sha "$live")" = "$old_sha" ]
}
temporary_ready() {
    [ -n "$1" ] || return 0
    binding_path=$1 binding_sha=$2
    [ -f "$binding_path" ] && [ ! -L "$binding_path" ] && [ -x "$binding_path" ] || return 1
    binding_parent=${binding_path%/*}
    while [ -n "$binding_parent" ]; do
        # the installed firmware binds its UI through exactly this link onto the read-only squashfs
        if [ "$binding_parent" = /tmp/disc-spotify-app ] && [ -L "$binding_parent" ]; then
            [ "$(readlink "$binding_parent")" = /opt/diskos/bin ] || return 1
        else
            [ -d "$binding_parent" ] && [ ! -L "$binding_parent" ] || return 1
        fi
        binding_parent=${binding_parent%/*}
    done
    binding_identity=$(ls -lidn "$binding_path") || return 1
    set -- $binding_identity
    [ "$#" -ge 5 ] && [ "$3" = 1 ] && [ "$4" = 0 ] || return 1
    # Root-owned executable, neither group nor world writable; unchanged across hashing.
    case "$2" in -??x?[!w]??[!w]?) ;; *) return 1;; esac
    [ "$(sha "$binding_path")" = "$binding_sha" ] &&
    [ ! -L "$binding_path" ] && [ "$binding_identity" = "$(ls -lidn "$binding_path")" ]
}
audio_helper_ready() { temporary_ready "${audio_helper:-}" "${audio_helper_sha:-}"; }
art_decoder_ready() { temporary_ready "${art_decoder:-}" "${art_decoder_sha:-}"; }
old_bindings_ready() {
    temporary_ready "${old_audio_helper:-}" "${old_audio_helper_sha:-}" &&
    temporary_ready "${old_art_decoder:-}" "${old_art_decoder_sha:-}"
}
old_environment() {
    same_pid "$ui_pid" "$ui_start" && [ -r /proc/$ui_pid/environ ] || return 1
    # Compare only supported bindings. No environment value is printed or exported.
    tr '\n\000' '\001\n' < /proc/$ui_pid/environ | awk \
        -v helper="${old_audio_helper:-}" -v decoder="${old_art_decoder:-}" '
        index($0,"DISC_AUDIO_HELPER_PATH=")==1 {
            h++; if(substr($0,length("DISC_AUDIO_HELPER_PATH=")+1)!=helper) bad=1
        }
        index($0,"DISC_SPOTIFY_ARTDEC_PATH=")==1 {
            d++; if(substr($0,length("DISC_SPOTIFY_ARTDEC_PATH=")+1)!=decoder) bad=1
        }
        END { exit bad || h>1 || d>1 || (!h && helper!="") || (!d && decoder!="") }
    ' || return 1
    same_pid "$ui_pid" "$ui_start"
}
retire() {
    # Revalidate immediately before each exact-PID signal; never signal a name.
    # A rename may change the old /proc/exe label; its inode/bytes stay authoritative.
    case "${5:-0}" in
        1) ui_live "$1" "$2" "$3" "$4" || return 1;;
        old) [ "$1:$2:$3:$4" = "$ui_pid:$ui_start:$old_inode:$old_sha" ] && old_ui || return 1;;
        0) ui "$1" "$2" "$3" "$4" || return 1;;
        *) return 1;;
    esac
    kill -KILL "$1" || return 1
    n=0
    while same_pid "$1" "$2"; do
        case "$(proc_state "$1")" in Z|X) return 0;; esac
        [ "$n" -lt 5 ] || return 1
        sleep 1; n=$((n + 1))
    done
}
launch() {
    launch_sha=$1
    launch_helper=${2:-}
    launch_decoder=${3:-}
    launch_kind=${4:-candidate}
    if [ "$launch_kind" = rollback ]; then
        [ "$launch_helper" = "${old_audio_helper:-}" ] &&
        [ "$launch_decoder" = "${old_art_decoder:-}" ] && old_bindings_ready || return 1
    else
        [ "$launch_kind" = candidate ] && [ "$launch_helper" = "${audio_helper:-}" ] &&
        [ "$launch_decoder" = "${art_decoder:-}" ] && audio_helper_ready && art_decoder_ready || return 1
    fi
    if [ "$reuse" = 1 ]; then
        same_live || return 1
        new_inode=$old_inode
    else
        [ "$(sha "$live")" = "$launch_sha" ] || return 1
        new_inode=$(inode "$live") || return 1
    fi
    rm -f "$stage/launch"
    # PID/start come from the detached shell before exec: setsid may fork.
    setsid sh -c '
        file=$1
        helper=$2
        decoder=${3:-}
        kind=${4:-candidate}
        IFS= read -r row < /proc/$$/stat || exit 1
        row=${row##*) }; set -- $row; shift 19
        printf "%s %s\n" "$$" "$1" > "$file" || exit 1
        if [ "$kind" = rollback ]; then
            unset DISC_AUDIO_HELPER_PATH DISC_SPOTIFY_ARTDEC_PATH
        fi
        if [ -n "$helper" ]; then
            DISC_AUDIO_HELPER_PATH=$helper
            export DISC_AUDIO_HELPER_PATH
        fi
        if [ -n "$decoder" ]; then
            DISC_SPOTIFY_ARTDEC_PATH=$decoder
            export DISC_SPOTIFY_ARTDEC_PATH
        fi
        exec mq_ui
    ' sh "$stage/launch" "$launch_helper" "$launch_decoder" "$launch_kind" </dev/null >/dev/null 2>&1 &
    launched=1
    n=0
    while [ "$n" -lt 5 ]; do
        sleep 1; n=$((n + 1))
        if [ -f "$stage/launch" ] && [ ! -L "$stage/launch" ]; then
            read -r new_pid new_start < "$stage/launch"
            case "$new_pid:$new_start" in *[!0-9:]*|:*) return 1;; esac
            if ui_live "$new_pid" "$new_start" "$new_inode" "$launch_sha"; then
                sleep 2
                ui_live "$new_pid" "$new_start" "$new_inode" "$launch_sha" && return 0
            fi
        fi
    done
    return 1
}
restore_bytes() {
    if [ "$reuse" = 1 ]; then same_live; return; fi
    [ "$(sha "$stage/previous")" = "$old_sha" ] &&
    cp "$stage/previous" "$stage/restore" && chmod 755 "$stage/restore" &&
    [ "$(sha "$stage/restore")" = "$old_sha" ] &&
    mv -f "$stage/restore" "$live" &&
    [ "$(sha "$live")" = "$old_sha" ]
}
finish() {
    result=$?
    trap - 0
    trap '' HUP INT TERM
    if [ "$success" != 1 ] && [ "$swapped" = 1 ]; then
        rollback=1
        if [ "$launched" = 1 ] && alive "$new_pid" "$new_start"; then
            retire "$new_pid" "$new_start" "$new_inode" "$new_sha" 1 || rollback=0
        fi
        if [ "$rollback" = 1 ] && restore_bytes; then
            if alive "$ui_pid" "$ui_start"; then
                # Old executable may still run after a failed retirement.
                old_ui || rollback=0
            else
                launch "$old_sha" "${old_audio_helper:-}" "${old_art_decoder:-}" rollback || rollback=0
            fi
        else rollback=0
        fi
        echo "ui_hotreplace rollback=$rollback"
        result=1
    fi
    if [ "$stopped" = 1 ]; then
        if watcher && kill -CONT "$watch_pid"; then
            echo 'ui_hotreplace watcher_resumed=1'
        else echo 'ui_hotreplace watcher_resumed=0'; result=1
        fi
    fi
    if [ "$ram_stage" = 1 ]; then
        rm -f "$stage/launch" && rmdir "$stage" || result=1
    elif [ "$uploaded" = 1 ] && [ "$swapped" = 0 ] &&
         [ ! -L "$stage" ] && [ "$(inode "$stage")" = "$upload_inode" ]; then
        # Nothing was activated. A half-written backup is safe to remove
        # only when this call created it. Never prune a rollback stage here.
        rm -f "$stage/candidate"
        if [ "$backup_started" = 1 ]; then rm -f "$stage/previous"; fi
        if [ "$receipt_tested" = 1 ]; then rm -f "$stage/launch"; fi
        rmdir "$stage" || result=1
    fi
    exit "$result"
}
trap finish 0
# Defer normal signals until a launch has a captured identity, so rollback
# cannot race an unrecorded child. Each handoff is bounded by the loops below.
trap 'abort=1' HUP INT TERM
[ "$(id -u)" = 0 ] || fail uid
[ -d /usr/data ] && [ ! -L /usr/data ] && [ ! -L /usr ] || fail userdata
if [ "$reuse" = 1 ]; then
    [ -d /tmp ] && [ ! -L /tmp ] && mkdir "$stage" || fail ram_stage
    ram_stage=1
fi
[ -d "$stage" ] && [ ! -L "$stage" ] || fail stage
set -- $(ls -ldn "$stage")
[ "$1" = drwx------ ] && [ "$3" = 0 ] && [ "$4" = 0 ] || fail stage_owner
if [ -n "$upload_inode" ]; then
    [ "$(inode "$stage")" = "$upload_inode" ] || fail upload_changed
    uploaded=1
fi
[ "$(command -v mq_ui)" = "$live" ] || fail path
regular "$live" || fail files
[ "$(sha "$live")" = "$old_sha" ] || fail old_sha
if [ "$reuse" = 0 ]; then
    regular "$stage/candidate" || fail files
    [ "$(sha "$stage/candidate")" = "$new_sha" ] || fail new_sha
fi
audio_helper_ready || fail audio_helper
art_decoder_ready || fail art_decoder
old_bindings_ready || fail old_bindings
old_inode=$(inode "/proc/$ui_pid/exe") || fail old_inode
[ "$(readlink /proc/$ui_pid/exe)" = "$ui_exe" ] || fail old_exe_path
old_ui || fail old_owner
old_environment || fail old_environment
[ "$(cat /proc/$ui_pid/comm)" = "$ui_comm" ] || fail old_comm
watcher || fail watcher_owner
case "$(proc_state "$watch_pid")" in S|R) ;; *) fail watcher_state;; esac
if [ "$reuse" = 1 ]; then
    same_live || fail old_live
else
    [ ! -e "$stage/previous" ] && [ ! -L "$stage/previous" ] || fail previous_exists
    backup_started=1
    cp "$live" "$stage/previous" && chmod 755 "$stage/previous" || fail backup
    regular "$stage/previous" && [ "$(sha "$stage/previous")" = "$old_sha" ] || fail backup_sha
fi
# mkdir can succeed even if there is no space left for the launcher to
# identify itself. Exercise the same path before stopping either process.
[ ! -e "$stage/launch" ] && [ ! -L "$stage/launch" ] || fail receipt_exists
receipt_tested=1
printf '%s\n' "$receipt" > "$stage/launch" &&
    [ "$(cat "$stage/launch")" = "$receipt" ] || fail launch_receipt
[ "$abort" = 0 ] || fail interrupted
# Set the flag before STOP so a normally delivered signal cannot strand it.
stopped=1
watcher && kill -STOP "$watch_pid" || fail watcher_stop
n=0
while [ "$(proc_state "$watch_pid")" != T ]; do
    [ "$n" -lt 5 ] && watcher || fail watcher_not_stopped
    sleep 1; n=$((n + 1))
done
old_ui || fail old_owner_changed
old_environment && old_bindings_ready || fail old_bindings_changed
audio_helper_ready && art_decoder_ready || fail candidate_bindings_changed
if [ "$reuse" = 1 ]; then
    same_live || fail old_live_changed
else
    [ "$(sha "$live")" = "$old_sha" ] || fail old_live_changed
fi
# Mark intent before activation or retirement. Both paths need binding rollback.
[ "$abort" = 0 ] || fail interrupted
swapped=1
if [ "$reuse" = 0 ]; then mv -f "$stage/candidate" "$live" || fail activate; fi
retire "$ui_pid" "$ui_start" "$old_inode" "$old_sha" old || fail retire_old
launch "$new_sha" "${audio_helper:-}" "${art_decoder:-}" || fail launch
[ "$abort" = 0 ] || fail interrupted
[ "$(sha "$live")" = "$new_sha" ] || fail active_sha
ui_live "$new_pid" "$new_start" "$new_inode" "$new_sha" || fail active_owner
success=1
echo "ui_hotreplace activated=1 pid=$new_pid start=$new_start sha=$new_sha reused=$reuse"
'''


def reuse_live(a):
    return a.old_sha == a.sha256 and a.ui_exe == "/usr/data/mq_ui"


def render(a, upload_inode=""):
    reuse = reuse_live(a)
    stage = "/tmp/" + Path(a.stage).name if reuse else a.stage
    fields = {"stage": stage, "reuse": str(int(reuse)), "upload_inode": upload_inode,
              "old_sha": a.old_sha, "new_sha": a.sha256,
              "ui_pid": str(a.ui_pid), "ui_start": str(a.ui_start), "ui_comm": a.ui_comm,
              "ui_exe": a.ui_exe, "ui_screen": a.ui_screen,
              "watch_pid": str(a.watcher_pid), "watch_start": str(a.watcher_start)}
    for name in ("audio_helper", "art_decoder", "old_audio_helper", "old_art_decoder"):
        if getattr(a, name) is not None:
            fields[name] = getattr(a, name)
            fields[name + "_sha"] = getattr(a, name + "_sha256")
    return "\n".join(f"{k}={shlex.quote(v)}" for k, v in fields.items()) + "\n" + REMOTE


def upload(ssh, stage, digest, data):
    capability = subprocess.run(ssh + ["command -v gunzip >/dev/null"], check=False,
                                timeout=8, stdin=subprocess.DEVNULL,
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if capability.returncode not in (0, 1, 127):
        return None
    reader = "cat"
    if capability.returncode == 0:
        data = gzip.compress(data, compresslevel=1, mtime=0)
        reader = "gunzip -c"
    # Only a stage created by this call is ours to discard on a partial upload.
    prepare = f'''set -eu
umask 077
[ -d /usr/data ] && [ ! -L /usr/data ] && [ ! -L /usr ] || exit 1
d={shlex.quote(stage)}
mkdir "$d"
trap 'rm -f "$d/candidate"; rmdir "$d"' 0
trap 'exit 1' HUP INT TERM
{reader} > "$d/candidate"
[ "$(sha256sum "$d/candidate" | cut -d' ' -f1)" = {digest} ]
chmod 755 "$d/candidate"
set -- $(ls -di "$d")
echo "$1"
trap - 0
'''
    result = subprocess.run(ssh + [prepare], input=data, check=False, timeout=45,
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    if result.returncode == 0 and re.fullmatch(rb"[1-9][0-9]{0,19}\n", result.stdout):
        return result.stdout.strip().decode("ascii")
    return None


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("host", "control", "stage", "sha256", "old-sha", "ui-comm"):
        p.add_argument("--" + name, required=True)
    for name in ("ui-pid", "ui-start", "watcher-pid", "watcher-start"):
        p.add_argument("--" + name, required=True, type=int)
    p.add_argument("--binary", required=True, type=Path)
    p.add_argument("--ui-exe", default="/usr/data/mq_ui",
                   help="freshly observed /proc/UI_PID/exe label, including an optional deleted suffix")
    p.add_argument("--ui-screen", choices=("settings",), default="",
                   help="explicitly bind mq_ui settings as the old process argv only")
    for name in ("audio-helper", "art-decoder", "old-audio-helper", "old-art-decoder"):
        p.add_argument("--" + name, help="exact temporary executable path; old bindings must match the old UI environment")
        p.add_argument("--" + name + "-sha256", help="required SHA-256 when --" + name + " is supplied")
    p.add_argument("--execute", action="store_true")
    a = p.parse_args()
    if not re.fullmatch(r"root@[A-Za-z0-9.-]+", a.host):
        p.error("explicit root@host required")
    if not re.fullmatch(r"/usr/data/\.disc-ui-hotreplace-[A-Za-z0-9_-]+", a.stage):
        p.error("stage must be a fresh /usr/data/.disc-ui-hotreplace-LABEL directory")
    if not re.fullmatch(r"/usr/data/(?:\.disc-ui-hotreplace-[A-Za-z0-9_-]+/)?mq_ui(?: \(deleted\))?", a.ui_exe):
        p.error("ui-exe must be the observed live or staged mq_ui label")
    if any(not re.fullmatch(r"[0-9a-f]{64}", x) for x in (a.sha256, a.old_sha)):
        p.error("exact SHA-256 values required")
    if any(x <= 1 for x in (a.ui_pid, a.ui_start, a.watcher_pid, a.watcher_start)):
        p.error("positive exact process identities required")
    if a.ui_comm not in ("exe", "mq_ui") or a.ui_pid == a.watcher_pid:
        p.error("invalid process identities")
    for name in ("audio_helper", "art_decoder", "old_audio_helper", "old_art_decoder"):
        path, pin = getattr(a, name), getattr(a, name + "_sha256")
        if (path is None) != (pin is None):
            p.error(name + " and its SHA-256 must be supplied together")
        if path is not None:
            if (not re.fullmatch(r"/tmp/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*", path)
                    or any(part in (".", "..") for part in path.split("/"))):
                p.error(name + " must be an absolute /tmp file path without traversal")
            if not re.fullmatch(r"[0-9a-f]{64}", pin):
                p.error("exact " + name + " SHA-256 required")
    if not a.execute:
        print(render(a), end="")
        return 0
    for part in (a.binary, *a.binary.parents):
        if part.is_symlink():
            p.error("binary path must not traverse symlinks")
    fd = os.open(a.binary, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as f:
        before = os.fstat(f.fileno())
        data = f.read(16 * 1024 * 1024 + 1)
        after = os.fstat(f.fileno())
    identity = lambda s: (s.st_dev, s.st_ino, s.st_mode, s.st_uid, s.st_gid,
                          s.st_nlink, s.st_size, s.st_mtime_ns, s.st_ctime_ns)
    if not stat.S_ISREG(before.st_mode) or identity(before) != identity(after) or not 0 < len(data) <= 16 * 1024 * 1024:
        p.error("binary must be a stable bounded regular file")
    if hashlib.sha256(data).hexdigest() != a.sha256:
        p.error("local SHA mismatch")
    # ProxyCommand=false prevents a fresh SSH connection if the master disappears.
    ssh = ["ssh", "-T", "-S", a.control, "-o", "BatchMode=yes", "-o", "ProxyCommand=false",
           "-o", "ConnectTimeout=5", a.host]
    subprocess.run(ssh[:-1] + ["-O", "check", a.host], check=True, timeout=8,
                   stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    upload_inode = ""
    if not reuse_live(a):
        try:
            upload_inode = upload(ssh, a.stage, a.sha256, data)
            if not upload_inode:
                print("ui_hotreplace failure=upload")
                return 1
        except subprocess.TimeoutExpired:
            print("ui_hotreplace failure=upload_timeout")
            return 1
    script = render(a, upload_inode)
    try:
        result = subprocess.run(ssh + ["sh -s"], input=script.encode(), timeout=45, check=False,
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    except subprocess.TimeoutExpired:
        print("ui_hotreplace remote_terminal_unknown=1")
        return 1
    # Remote output is fixed fields only; never relay UI or arbitrary stderr.
    for line in result.stdout.decode("ascii", "replace").splitlines():
        if re.fullmatch(r"ui_hotreplace [a-z0-9_= .-]{1,256}", line):
            print(line)
    return result.returncode


if __name__ == "__main__":
    raise SystemExit(main())
