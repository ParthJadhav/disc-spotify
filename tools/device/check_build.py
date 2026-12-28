"""Try a MIPS build from RAM, play two short windows, then restore the base install."""
import argparse
from contextlib import ExitStack, contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BUILD = ROOT / "build"
sys.path.insert(0, str(HERE))
import check_player as player
from check_player import CheckFailed as Refused

BINARIES = {"native": "disc-resident-service", "helper": "disc-audio", "ui": "mq_ui"}
SERIES_FILE = ".riffnook-workload-v1"
DIGEST = re.compile("[0-9a-f]{64}")
LABEL = re.compile("trial_[0-9a-f]{16}")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def require(condition, reason):
    if not condition:
        raise Refused(reason)


def selection_ticket(instance, duration, row):
    # Bind recovery to the same fields checked by the on-device guard.
    # The private receipt never includes titles, artists or the instance.
    return sha(json.dumps([instance, row["title"], row["artist"], duration]).encode())


def require_quiet(playback, queue, ticket):
    """Only retire an empty player or the exact trial's single selection."""
    phase, generation = playback["phase"], playback["generation"]
    require(not any(playback[k] for k in ("load_pending", "control_pending", "sink_running")),
            "playback_busy")
    if phase == "idle" and generation == 0 and queue["kind"] == "none":
        return
    require(phase in ("paused", "stopped") and generation in (1, 2) and
            queue["generation"] == generation and queue["kind"] == "radio" and queue["epoch"] == 1 and
            ticket == selection_ticket(queue["instance_id"], queue["current"]["duration_ms"], queue["current"]),
            "unowned_playback")


def stage_build(work, with_ui, service_only=False):
    files = {}
    for role, name in BINARIES.items():
        if (role == "ui" and not with_ui) or (role == "helper" and service_only):
            continue
        base = BUILD / role
        receipt = json.loads((base / f"build-{role}.json").read_bytes())
        data = (base / name).read_bytes()
        require(0 < len(data) <= 16 * 1024 * 1024 and
                sha(data) == receipt["sha256"][name], "build_receipt_mismatch")
        # A concurrent rebuild cannot change the bytes after validation.
        files[role] = work / name
        files[role].write_bytes(data)
    return files


def verify(record, current):
    require(current["boot"] == record["boot"], "different_boot")
    source = current["source"]
    require(source in ("base", "ram") and current["binding"] in ("base", "ram"),
            "unrecognized_installation")
    if record.get("service_only"):
        require(current["binding"] == "base", "unexpected_ui_binding")
    require(all(current[key] == record[source][key] for key in ("native", "helper")) and
            current["art"] == record["base"]["art"] and
            current["ui"] in (record["base"]["ui"], record["ram"]["ui"]), "build_changed")


def matched(record, current, source):
    verify(record, current)
    binding = "base" if record.get("service_only") else source
    return (current["source"] == source and current["binding"] == binding and
            current["ui"] == record[source]["ui"])


def inspect_install(device, record, report):
    """Observe the original installation without granting authority over a new boot."""
    label = record["label"]
    require(LABEL.fullmatch(label) and DIGEST.fullmatch(record["boot"]), "invalid_receipt")
    service_only = record.get("service_only", False)
    before = device.snapshot(label, service_only=service_only)
    report["same_boot"] = before["boot"] == record["boot"]
    require(before["source"] == "base", "trial_service_active")
    require(before["binding"] == "base", "trial_ui_binding")
    require(all(before[k] == record["base"][k] for k in ("native", "helper", "art", "ui")),
            "build_changed")
    device.quiet(None)
    idle = device.observe("idle")
    after = device.snapshot(label, service_only=service_only)
    report["same_boot"] = before["boot"] == after["boot"] == record["boot"]
    require(after == before, "base_changed")
    report["installed"] = idle
    report["success"] = True


def save_record(directory, record):
    with tempfile.NamedTemporaryFile("w", dir=directory, delete=False) as handle:
        json.dump(record, handle)
        handle.flush()
        os.fsync(handle.fileno())
    Path(handle.name).replace(directory / "receipt.json")


def rebind(device, directory, record, binary):
    # A disconnected activation can leave an upload or rollback stage behind.
    # Record a fresh name before each attempt. Recovery never overwrites one.
    stage = record["label"] + "_" + os.urandom(8).hex()
    record["ui_stages"].append(stage)
    save_record(directory, record)
    device.ui(stage, binary)


def restore(device, directory, record, report):
    # Report only fixed step names. Never copy remote output, paths or the
    # private receipt into a failure report.
    report["restore_step"] = "check_backup"
    label = record["label"]
    require(LABEL.fullmatch(label), "invalid_label")
    original = directory / "original-ui"
    service_only = record.get("service_only", False)
    if service_only:
        require(service_only is True and record["ui_stages"] == [] and
                all(record["ram"][k] == record["base"][k] for k in ("helper", "ui")),
                "invalid_receipt")
    else:
        require(not original.is_symlink() and sha(original.read_bytes()) == record["base"]["ui"],
                "invalid_backup")
    report["restore_step"] = "reconcile"
    device.reconcile(label, record["boot"], record["base"])
    report["restore_step"] = "inspect_owner"
    current = device.snapshot(label, recovering=True, service_only=service_only)
    verify(record, current)
    if current["source"] == "ram":
        report["restore_step"] = "check_playback"
        device.quiet(record["ticket"])
        report["restore_step"] = "restore_native"
        device.native(label, record["boot"])
        report["restore_step"] = "verify_native"
        current = device.snapshot(label)
        verify(record, current)
    require(current["source"] == "base", "restore_incomplete")
    # A failed activation can leave the original UI bound and the newly
    # restarted supervisor still reopening the session.
    report["restore_step"] = "wait_for_install"
    device.quiet(None)
    if not matched(record, current, "base"):
        require(not service_only, "unexpected_ui_binding")
        report["restore_step"] = "restore_ui"
        rebind(device, directory, record, original)
    report["restore_step"] = "verify_ui"
    require(matched(record, device.snapshot(label), "base"), "restore_incomplete")
    report["restore_step"] = "release_native"
    device.cleanup(label, record["boot"])
    report["restore_step"] = "verify_idle"
    report["installed"] = device.observe("idle")
    report["restore_step"] = "verify_install"
    require(matched(record, device.snapshot(label), "base"), "restore_incomplete")
    report["restore_step"] = "release_ui"
    for stage in record["ui_stages"]:
        require(re.fullmatch(label + "_[0-9a-f]{16}", stage), "invalid_stage")
        device.release_ui(stage, record["base"]["ui"], record["ram"]["ui"])
    if not service_only:
        report["restore_step"] = "release_backup"
        original.unlink()
    del report["restore_step"]
    report["restored"] = True


def outside_checkout(folder):
    require(folder.is_absolute() and not folder.is_symlink(), "private_directory_required")
    try:
        folder = folder.resolve()
    except RuntimeError:
        # Older Python versions raise RuntimeError for a symlink loop.
        raise Refused("private_directory_required") from None
    require(folder != ROOT and ROOT not in folder.parents, "outside_checkout_required")
    return folder


@contextmanager
def workload_series(args, folder):
    """Pin one public Search result across restarts without saving the query or track."""
    if folder is None:
        yield None
        return
    folder = outside_checkout(folder)
    fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        st = os.fstat(fd)
        require(st.st_uid == os.getuid() and not st.st_mode & 0o077, "private_directory_required")
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Refused("series_busy") from None

        # Three fixed-width fields. A random salt keeps the identifier local to
        # the series. Reject changes to known inputs before touching the DISC.
        try:
            source = os.open(SERIES_FILE, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
        except FileNotFoundError:
            salt, previous, track = os.urandom(32), None, None
        else:
            with os.fdopen(source, "rb") as stream:
                st = os.fstat(source)
                require(stat.S_ISREG(st.st_mode) and st.st_uid == os.getuid() and not st.st_mode & 0o077,
                        "invalid_series")
                data = stream.read(97)
            require(len(data) == 96, "invalid_series")
            salt, previous, track = data[:32], data[32:64], data[64:]
        plan = hashlib.sha256(salt + json.dumps([args.search, args.select_row, args.seconds,
                                                 args.profile, args.service_only]).encode()).digest()
        require(previous is None or previous == plan, "workload_changed")

        def match(index, duration, row):
            require(index == args.select_row - 1 and type(duration) is int and duration > 0 and
                    isinstance(row, dict) and isinstance(row.get("uri"), str) and
                    re.fullmatch(r"spotify:track:[a-zA-Z0-9]{22}", row["uri"]) and
                    all(isinstance(row.get(k), str) for k in ("title", "artist")), "workload_unavailable")
            media = json.dumps([row["uri"], row["title"], row["artist"], duration]).encode()
            identifier = hashlib.sha256(plan + media).digest()
            if track is None:
                # Exclusive creation. An interrupted write fails closed on the next run.
                dest = os.open(SERIES_FILE, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=fd)
                with os.fdopen(dest, "wb") as output:
                    output.write(salt + plan + identifier)
                    output.flush()
                    os.fsync(dest)
            require(track is None or identifier == track, "workload_changed")
            return identifier.hex()

        yield match
    finally:
        os.close(fd)


def run(device, args, work, report, match):
    directory = args.directory
    files = stage_build(work, args.with_ui, args.service_only)
    label = "trial_" + os.urandom(8).hex()
    initial = device.snapshot(label)
    require(initial["source"] == initial["binding"] == "base", "base_install_required")
    report["before"] = device.observe("idle")
    original_ui = device.ui_identity if args.service_only else None
    base = {key: initial[key] for key in ("ui", "native", "helper", "art")}
    ram = {key: sha(path.read_bytes()) for key, path in files.items()}
    if args.service_only:
        ram.update(helper=base["helper"], ui=base["ui"])
    else:
        original = directory / "original-ui"
        data = device.original()
        require(0 < len(data) <= 16 * 1024 * 1024 and sha(data) == initial["ui"], "invalid_backup")
        with original.open("xb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        files.setdefault("ui", original)
        if ram.setdefault("ui", base["ui"]) != base["ui"]:
            device.check_space(len(data), files["ui"].stat().st_size)
    record = dict(label=label, boot=initial["boot"], base=base, ram=ram, ticket=None,
                  ui_stages=[], service_only=args.service_only)
    report["service_only"] = args.service_only
    report["build"] = {role: digest[:12] for role, digest in ram.items()}
    save_record(directory, record)
    require(matched(record, device.snapshot(label), "base"), "base_changed")
    device.quiet(None)
    try:
        device.native(label, record["boot"], files, base["native"],
                      installed_helper=base["helper"] if args.service_only else None)
        current = device.snapshot(label, service_only=args.service_only)
        verify(record, current)
        require(current["source"] == "ram", "unexpected_owner")
        started = time.monotonic()
        device.quiet(None)
        report["startup_wait_ms"] = int((time.monotonic() - started) * 1000)
        if not args.service_only:
            rebind(device, directory, record, files["ui"])
        require(matched(record, device.snapshot(label, service_only=args.service_only), "ram"),
                "unexpected_owner")
        report["candidate"] = device.observe("idle")
        if args.service_only:
            require(device.ui_identity == original_ui, "ui_restarted")
        row, identity = device.prepare(args)
        require(row[2] == 0, "unexpected_playback")
        if match is not None:
            report["workload_id"] = match(row[3], row[4], identity)
            report["requested_seconds"] = args.seconds
        record["ticket"] = selection_ticket(row[0], row[4], identity)
        save_record(directory, record)
        try:
            report["playback"] = device.play(args, row)
        except Refused as error:
            if str(error) == "refused":
                record["ticket"] = None
                save_record(directory, record)
            raise
        require(matched(record, device.snapshot(label, service_only=args.service_only), "ram"),
                "unexpected_owner")
        report["timings"] = device.timings(label)
    finally:
        try:
            restore(device, directory, record, report)
        except ERRORS as error:
            report["restore_error"] = reason(error)
    # The installed idle check refreshed the process identities. A restart
    # invalidates this comparison even when the restoration itself succeeded.
    if args.service_only and report.get("restored"):
        require(device.ui_identity == original_ui, "ui_restarted")


ERRORS = (Refused, OSError, ValueError, TypeError, KeyError, OverflowError, IndexError,
          StopIteration, RecursionError, subprocess.SubprocessError, KeyboardInterrupt)


def reason(error):
    # SSH stderr and server responses can contain private data.
    return str(error) if isinstance(error, Refused) else "operation_failed"


def execute(args, device):
    event = "disc_build_inspect_v1" if args.action == "inspect" else "disc_build_check_v1"
    report = dict(event=event, success=False, restored=False)
    try:
        args.directory = directory = outside_checkout(args.directory)
        with ExitStack() as stack:
            if args.action == "run":
                match = stack.enter_context(workload_series(args, args.series))
                directory.mkdir(mode=0o700)
            st = directory.stat()
            require(stat.S_ISDIR(st.st_mode) and st.st_uid == os.getuid() and not st.st_mode & 0o077,
                    "private_directory_required")
            lock = stack.enter_context((directory / "lock").open("rb" if args.action == "inspect" else "a"))
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            if args.action == "inspect":
                inspect_install(device, json.loads((directory / "receipt.json").read_bytes()), report)
                return report
            if args.action == "restore":
                restore(device, directory, json.loads((directory / "receipt.json").read_bytes()), report)
            else:
                with tempfile.TemporaryDirectory(dir=directory) as work:
                    run(device, args, Path(work), report, match)
            report["success"] = report["restored"] and "restore_error" not in report
    except ERRORS as error:
        report["reason"] = reason(error)
    return report


def parse(argv):
    p = argparse.ArgumentParser(description=__doc__)
    commands = p.add_subparsers(dest="action", required=True)
    run = commands.add_parser("run", help="temporarily replace an idle base install and play audio")
    run.add_argument("directory", type=Path, help="new absolute private directory outside the checkout")
    run.add_argument("--series", type=Path, help="private directory for matching the same public track across trials")
    run.add_argument("--search", required=True, help="public search phrase")
    run.add_argument("--select-row", type=int, choices=range(1, 21), required=True)
    run.add_argument("--seconds", type=int, choices=range(3, 11), default=3)
    modes = run.add_mutually_exclusive_group()
    modes.add_argument("--with-ui", action="store_true", help="also test the built UI")
    modes.add_argument("--service-only", action="store_true",
                       help="use the installed audio helper and leave the UI running")
    run.add_argument("--profile", action="store_true", help="measure CPU and memory during both playing windows")
    recovery = commands.add_parser("restore", help="finish an interrupted restore, without playback")
    recovery.add_argument("directory", type=Path)
    inspect = commands.add_parser("inspect", help="check the installed build and idle state without restoring")
    inspect.add_argument("directory", type=Path)
    args = p.parse_args(argv)
    if args.action == "run" and (not args.search.isprintable() or args.search.strip() != args.search
                                 or not 1 <= len(args.search.encode()) <= 96):
        p.error("use a public query of 1–96 printable bytes with no outer spaces")
    return args


# Return only known roles and digests. Reject other stages, updater-selected
# installations, stale executable labels and unknown UI helper bindings.
INSPECT = r"""
set -eu
d=/tmp/disc-dev/$1
base=/opt/diskos/bin
alias=/tmp/disc-spotify-app
run=/run/disc-spotify
[ "$(readlink "$alias")" = "$base" ] || exit 2
[ ! -e /tmp/.disc_spotify_selection ] && [ ! -L /tmp/.disc_spotify_selection ] &&
    [ -f /tmp/.diskos_ready ] && [ ! -L /tmp/.diskos_ready ] && "$base/diskos-selected" || exit 2
n= u= h=
for p in /proc/[0-9]*; do
    path=$(readlink "$p/exe" 2>/dev/null) || continue
    case "$path" in
      */disc-resident-service) [ -z "$n" ] || exit 3; n=$p;;
      */disc-audio)
        if tr '\000' '\n' < "$p/cmdline" | grep -Fxq -- --dacp-publish; then continue; fi
        [ -z "$h" ] || exit 3; h=$p;;
      /usr/data/mq_ui) [ -z "$u" ] || exit 3; u=$p;;
    esac
done
[ -n "$n" ] && [ -n "$u" ] || exit 4
case "$(readlink "$n/exe")" in
  "$base/disc-resident-service")
    source=base
    root=$base
    [ ! -e "$run/native.stop" ] && [ -f "$run/native.owner" ] || exit 5
    read -r pid start inode < "$run/native.owner" || exit 5
    [ "$n" = "/proc/$pid" ] && [ "$(cat "$run/native.pid")" = "$pid" ] &&
    [ "$(ls -diL "$n/exe" | awk '{print $1}')" = "$inode" ] &&
    [ "$(awk '{sub(/^.*\) /,"");print $20}' "$n/stat")" = "$start" ] || exit 5
    [ -f "$run/native.watch" ] && read -r watcher since < "$run/native.watch" || exit 5
    case "$watcher:$since" in *[!0-9:]*|:*|*:) exit 5;; esac
    parent=$(awk '{sub(/^.*\) /,"");print $2}' "$n/stat") || exit 5
    # BusyBox can leave the supervisor's shell between the recorded
    # watch process and the resident child. Accept only the same init script.
    if [ "$parent" != "$watcher" ]; then
        [ "$(cat "/proc/$parent/comm")" = S99disc_spotify ] &&
          [ "$(awk '{sub(/^.*\) /,"");print $2}' "/proc/$parent/stat")" = "$watcher" ] || exit 5
    fi
    [ "$(cat "/proc/$watcher/comm")" = S99disc_spotify ] &&
      [ "$(awk '{sub(/^.*\) /,"");print $20}' "/proc/$watcher/stat")" = "$since" ] || exit 5;;
  "$d/disc-resident-service")
    source=ram
    root=$d
    [ ! -L /tmp/disc-dev ] && [ ! -L "$d" ] && [ -f "$d/restore-init" ] &&
    [ "$n" = "/proc/$(cat "$d/native.pid")" ] || exit 5;;
  *) exit 5;;
esac
[ "$n/exe" -ef "$root/disc-resident-service" ] && [ "$u/exe" -ef /usr/data/mq_ui ] || exit 6
if [ "$source" = ram ] && [ "${3:-}" = service ]; then
    # The installed helper can have the same hash as a staged one. Check
    # the launch argument, actual child and inode, including during recovery.
    [ ! -e "$d/disc-audio" ] && [ ! -L "$d/disc-audio" ] &&
      tr '\000' '\n' < "$n/cmdline" | awk -v h="$base/disc-audio" '
        prev=="--audio-helper" {count++; if ($0==h) ok=1}
        {prev=$0}
        END {exit !(count==1 && ok)}
      ' || exit 6
    root=$base
fi
if [ -n "$h" ]; then
    helper=$h/exe
    [ "$helper" -ef "$root/disc-audio" ] &&
      [ "/proc/$(awk '{sub(/^.*\) /,"");print $2}' "$h/stat")" = "$n" ] || exit 6
else
    # A managed helper may fail before accepting its first request.
    # Only retirement can use the expected file as identity proof.
    [ "$source" = ram ] && [ "${2:-}" = recover ] || exit 4
    helper=$root/disc-audio
    [ -f "$helper" ] && [ ! -L "$helper" ] || exit 6
fi
value() { tr '\000' '\n' < "$u/environ" | sed -n "s/^$1=//p"; }
case "$(value DISC_AUDIO_HELPER_PATH)" in
  "$alias/disc-audio") binding=base;;
  "$d/disc-audio") binding=ram;;
  *) exit 7;;
esac
[ "$(value DISC_SPOTIFY_ARTDEC_PATH)" = "$alias/diskos-artdec" ] || exit 7
echo "$source $binding"
for file in /proc/sys/kernel/random/boot_id "$n/exe" "$helper" "$u/exe" "$base/diskos-artdec"; do
    sha256sum "$file" | cut -d' ' -f1
done
"""

# Distinguish an absent process from a changed installation or binding.
# These codes belong to INSPECT only. Other scripts reuse exit statuses.
INSPECTION_ERRORS = {
    2: "unexpected_installation", 3: "duplicate_process", 4: "missing_process",
    5: "unexpected_owner", 6: "unexpected_executable", 7: "unexpected_ui_binding",
}

# Only the recorded boot and owner may release a stranded lock. flock
# distinguishes a stale transfer from one still running after host loss.
# With no resident or helper left, an empty init stop record and trial
# restoration marker are evidence that our handoff needs to restart init.
RECONCILE = r"""
set -eu
d=/tmp/disc-dev/$1
lock=/tmp/disc-dev/.upload
run=/run/disc-spotify
base=/opt/diskos/bin
[ "$(sha256sum /proc/sys/kernel/random/boot_id | cut -d' ' -f1)" = "$2" ] &&
    [ "$(readlink /tmp/disc-spotify-app)" = "$base" ] &&
    [ ! -L /tmp/disc-dev ] && [ ! -L "$d" ] && [ ! -L "$lock" ] || exit 2
if [ -e "$lock" ]; then
    [ -f "$lock" ] || exit 3
    exec 9<"$lock"
    flock -n 9 && [ /proc/self/fd/9 -ef "$lock" ] && [ "$(cat "$lock")" = "$d" ] || exit 3
    trap 'if [ /proc/self/fd/9 -ef "$lock" ]; then rm -f "$lock"; fi' EXIT
fi
helper=0
for p in /proc/[0-9]*; do
    case "$(readlink "$p/exe" 2>/dev/null)" in
      */disc-resident-service) exit 0;;
      */disc-audio) helper=1;;
    esac
done
[ "$helper" = 0 ] && [ -f "$d/restore-init" ] && [ "$(cat "$d/trial")" = "$2" ] &&
    [ -f "$run/native.stop" ] && [ ! -L "$run/native.stop" ] && [ ! -s "$run/native.stop" ] &&
    [ ! -e "$run/native.owner" ] && [ ! -e "$run/native.pid" ] && [ ! -e "$run/control.lock" ] &&
    [ ! -e /tmp/.disc_spotify_selection ] && [ ! -L /tmp/.disc_spotify_selection ] &&
    [ -f /tmp/.diskos_ready ] && [ ! -L /tmp/.diskos_ready ] && "$base/diskos-selected" &&
    [ "$(sha256sum "$base/disc-resident-service" | cut -d' ' -f1)" = "$3" ] &&
    [ "$(sha256sum "$base/disc-audio" | cut -d' ' -f1)" = "$4" ] || exit 4
if [ -f "$run/native.watch" ]; then
    read -r w since < "$run/native.watch"
    case "$w" in ''|*[!0-9]*) exit 4;; esac
    [ ! -e "/proc/$w" ] || exit 4
fi
DISC_SPOTIFY_START=ui /etc/init.d/S99disc_spotify start 9<&- >/dev/null
"""

# run-native --restore retains the helper until the UI has been rebound.
# Remove only this run's known files after checking all live references.
RELEASE = r"""
set -eu
d=/tmp/disc-dev/$1
[ ! -L /tmp/disc-dev ] && [ ! -L "$d" ] && [ ! -e /tmp/disc-dev/.upload ] || exit 2
[ -d "$d" ] || exit 0
[ ! -L "$d/trial" ] && [ "$(cat "$d/trial")" = "$2" ] || exit 3
for p in /proc/[0-9]*; do
    case "$(readlink "$p/exe" 2>/dev/null)" in
      "$d/"*) exit 4;;
      /usr/data/mq_ui) if tr '\000' '\n' < "$p/environ" | grep -Fq "$d/"; then exit 4; fi;;
    esac
done
rm -f "$d/disc-resident-service" "$d/disc-audio" "$d/native.exit" "$d/native.pid" "$d/native.stderr" "$d/native.stdout" "$d/restore-init" "$d/trial"
rmdir "$d"
"""


RELEASE_UI = r"""
set -eu
for root in /usr/data /tmp; do
    d=$root/.disc-ui-hotreplace-$1
    [ ! -L "$root" ] && [ ! -L "$d" ] || exit 1
    [ -d "$d" ] || continue
    [ "$(ls -ldn "$d" | awk '{print $1,$3,$4}')" = "drwx------ 0 0" ] || exit 2
    for file in "$d/previous" "$d/restore" "$d/candidate"; do
        [ ! -L "$file" ] || exit 3
        [ -e "$file" ] || continue
        [ -f "$file" ] || exit 3
        digest=$(sha256sum "$file" | cut -d' ' -f1)
        [ "$digest" = "$2" ] || [ "$digest" = "$3" ] || exit 3
    done
    rm -f "$d/launch" "$d/previous" "$d/candidate" "$d/restore"
    rmdir "$d"
done
"""


def parse_snapshot(raw):
    fields = raw.decode("ascii").split()
    require(len(fields) == 7 and all(k in ("base", "ram") for k in fields[:2]) and
            all(DIGEST.fullmatch(value) for value in fields[2:]), "invalid_snapshot")
    return dict(zip(("source", "binding", "boot", "native", "helper", "ui", "art"), fields))


def receiver_clock(report):
    """Project the successful START checkpoints, without the helper report."""
    for key, expected in (("state", 2), ("kind", 0), ("start_phase", 6), ("start_error", 0)):
        if type(report.get(key)) is not int or report[key] != expected:
            return None
    steps = report.get("start_completed_ms")
    if type(steps) is not list or len(steps) != 5:
        return None
    times = steps + [report.get("start_elapsed_ms")]
    if all(type(t) is int and 0 <= t <= 4000 for t in times) and times == sorted(times):
        return times
    return None


def packet_detail(data):
    """Keep only counters from a helper that can locate its peak interval."""
    fields = ("max_gap_packet", "padded_stop_gap_us", "over_100_ms")
    options = ("keepalives", "max_keepalive_us", "keepalive_error", "max_after_keepalive_us")
    result = {key: data.get(key) for key in fields}
    if any(key in data for key in options):
        result.update((key, data.get(key)) for key in options)
    if not all(type(v) is int and 0 <= v < 2 ** 32 for v in result.values()):
        return None
    if result["max_gap_packet"] < 2:
        return None
    # Newer services fill missing counters from older helpers with zeros.
    # A peak position alone does not establish OPTIONS instrumentation.
    if not any(result.get(key) for key in options):
        return {key: result[key] for key in fields}
    return result


def timings(raw):
    """Older builds can lack these events. Never print raw diagnostic fields."""
    fields = {"disc_select_first_pcm_v1": ("select_ms", "metadata_ms", "key_ms",
                                          "stream_ms", "load_first_pcm_ms"),
              "disc_sender_timing_v1": ("packets", "max_gap_us", "over_30_ms"),
              "disc_audio_wait_v1": ("wait_us",)}
    result = []
    trace = []
    details = []
    lines = raw.splitlines()
    complete = len(lines) < 20
    for line in lines[-20:]:
        try:
            obj = json.loads(line)
            event = obj["event"]
            if event == "disc_managed_helper_report_v1":
                state = obj.get("state")
                if state == 2:
                    trace.append(("start", receiver_clock(obj)))
                elif type(state) is not int or state not in (1, 4, 6):
                    # Even a flush without a packet summary splits a window.
                    complete = False
                continue
            if event in ("disc_log_dropped_v1", "disc_sender_fault_v1"):
                complete = False
                continue
            if event == "disc_sender_timing_v1":
                trace.append(("stop", None))
            data = obj.get("sender", obj) if event == "disc_sender_timing_v1" else obj
            values = {key: data[key] for key in fields[event]}
            if all(type(v) is int and 0 <= v < 2 ** 32 for v in values.values()):
                if event == "disc_select_first_pcm_v1":
                    # Resolution and decode timing were introduced separately.
                    for key in ("resolve_ms", "before_prepare_ms", "stop_ms", "scratch_ms",
                                "load_decoded_ms", "pacer_ms"):
                        value = data.get(key)
                        if type(value) is int and 0 <= value < 2 ** 32:
                            values[key] = value
                result.append(dict(event=event, **values))
                if event == "disc_sender_timing_v1" and type(obj.get("state")) is int and obj["state"] == 4:
                    trace[-1] = ("stop", result[-1])
                    details.append(packet_detail(data))
        except (KeyError, TypeError, ValueError, RecursionError):
            complete = False
            continue
    # A flush, extra start, malformed report or truncated tail makes
    # attribution ambiguous. Keep the existing packet metrics in that case.
    if (complete and len(result) <= 16 and
            [kind for kind, _ in trace] == ["start", "stop", "start", "stop"] and
            all(value is not None for _, value in trace)):
        have_details = all(details)
        for (_, clock), (_, sender), detail in zip(trace[::2], trace[1::2], details):
            sender["receiver_ms"] = clock
            if have_details:
                sender["packet_detail"] = detail
    return result[-16:]


class Device:
    def __init__(self, host, control, *, profile=False):
        self.host, self.control = host, control
        self.profile = profile
        self.watch = []

    @property
    def ui_identity(self):
        require(len(self.watch) == 2 * len(player.ROLES), "profile_unavailable")
        index = 2 * player.ROLES.index("ui")
        return self.watch[index], self.watch[index + 1]

    def shell(self, script, *args, timeout=12):
        proc = subprocess.run(["ssh", "-T", "-S", self.control, "-o", "BatchMode=yes",
                               "-o", "ProxyCommand=false", "-o", "ConnectTimeout=5",
                               self.host, "sh", "-s", "--", *args], input=script.encode(),
                              capture_output=True, timeout=timeout)
        if proc.returncode == 255:
            raise Refused("ssh_failed")
        if script == INSPECT and proc.returncode in INSPECTION_ERRORS:
            raise Refused(INSPECTION_ERRORS[proc.returncode])
        require(not proc.returncode, "device_refused")
        return proc.stdout

    def snapshot(self, label, *, recovering=False, service_only=False):
        require(LABEL.fullmatch(label), "invalid_label")
        return parse_snapshot(self.shell(INSPECT, label, "recover" if recovering else "verify",
                                         "service" if service_only else "pair"))

    def reconcile(self, label, boot, base):
        require(LABEL.fullmatch(label) and all(DIGEST.fullmatch(v) for v in
                (boot, base["native"], base["helper"])), "invalid_receipt")
        self.shell(RECONCILE, label, boot, base["native"], base["helper"], timeout=40)

    def cleanup(self, label, boot):
        require(LABEL.fullmatch(label) and DIGEST.fullmatch(boot), "invalid_receipt")
        self.shell(RELEASE, label, boot)

    def check_space(self, original, replacement):
        # Budget both stages, an additional copy for rollback and a margin.
        needed = 2 * (original + replacement) + max(original, replacement) + 1024 * 1024
        free = self.shell("df -k /usr/data | awk 'NR==2{print $4}'\n")
        require(free.strip().isdigit() and int(free) * 1024 >= needed, "insufficient_userdata")

    def release_ui(self, stage, original, replacement):
        require(DIGEST.fullmatch(original) and DIGEST.fullmatch(replacement), "invalid_receipt")
        self.shell(RELEASE_UI, stage, original, replacement)

    def timings(self, label):
        require(LABEL.fullmatch(label), "invalid_label")
        return timings(self.shell(r"""
file=/tmp/disc-dev/$1/native.stderr
[ -f "$file" ] && [ ! -L "$file" ] || exit 0
grep -E 'disc_(select_first_pcm|sender_timing|audio_wait|managed_helper_report|log_dropped|sender_fault)_v1' "$file" | tail -20 | cut -c1-2048
""", label))

    def original(self):
        return self.shell("head -c 16777217 /usr/data/mq_ui\n", timeout=60)

    def launch(self, tool, *args, boot="-"):
        env = dict(os.environ, DISC_RUN="/tmp/disc-spotify-app", DISC_PRESERVE_UI_BACKUPS="1")
        env["DISC_TRIAL_BOOT"] = boot
        proc = subprocess.run([HERE / tool, *args], env=env,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=180)
        require(not proc.returncode, "native_handoff" if tool == "run-native.sh" else "ui_handoff")

    def native(self, label, boot, binaries=None, expected=None, installed_helper=None):
        if binaries is None:
            self.launch("run-native.sh", "--restore", label, boot=boot)
        elif installed_helper is not None:
            self.launch("run-native.sh", "--from-idle", expected, "--installed-helper", installed_helper,
                        label, binaries["native"], boot=boot)
        else:
            self.launch("run-native.sh", "--from-idle", expected, label, binaries["native"], binaries["helper"],
                        boot=boot)

    def ui(self, label, path):
        self.launch("deploy-ui.sh", label, path)

    def quiet(self, ticket):
        def read(command):
            raw = player.run_probe(self.host, self.control, 0, mode="catalog",
                                   args=(json.dumps(dict(v=8, command=command)),))
            reply = json.loads(raw)
            require(reply["ok"] is True and reply["accepted"] is False and
                    reply["error"] is None, "catalog_refused")
            return reply

        # On a cold session a single recovery sequence can exceed 70 s.
        # Budget from the first read, even if phases keep alternating.
        started = time.monotonic()
        while True:
            state = read("status")["state"]
            pb = state["playback"]
            require(pb["phase"] in ("idle", "paused", "stopped"), "unowned_playback")
            if not (state["busy"] or state["load_queued"] or state.get("reconnecting")):
                break
            reopening = (state["phase"] == "recovering" and not state["grant_present"]
                         and not state["load_queued"] and not state.get("reconnecting")
                         and pb["phase"] == "idle" and pb["generation"] == 0
                         and not any(pb[k] for k in ("load_pending", "control_pending", "sink_running")))
            require(time.monotonic() - started < (120 if reopening else 35), "service_not_ready")
            time.sleep(1 if reopening else 0.4)
        queue = read("queue_status")["queue"]
        require(not queue["pending"], "queue_changed")
        require_quiet(pb, queue, ticket)

    def observe(self, phase, selection=None):
        return player.observe(self.host, self.control, phase, 3, selection=selection,
                              watch=self.watch if phase == "idle" else None)

    def prepare(self, args):
        return player.search_row(self.host, self.control, args.search, args.select_row - 1,
                                 2 * args.seconds + 10, with_row=True)

    def play(self, args, row):
        if self.profile:
            require(len(self.watch) == 2 * len(player.ROLES), "profile_unavailable")
            row = (*row, *self.watch)
        raw = player.run_probe(self.host, self.control, args.seconds, mode="qualify", args=row)
        public, generation, epoch = player.qualification(raw, args.seconds, row[2], profile=self.profile)
        public["post_stop"] = self.observe("stopped", (row[0], generation, epoch))
        return public


def main():
    args = parse(sys.argv[1:])
    host, control = os.environ.get("DISC_HOST", ""), os.environ.get("DISC_CONTROL", "")
    if not re.fullmatch(r"root@[a-zA-Z0-9.-]+", host) or not control:
        sys.exit("Set DISC_HOST to root@host and DISC_CONTROL to its authenticated SSH master.")
    report = execute(args, Device(host, control, profile=args.action == "run" and args.profile))
    print(json.dumps(report, separators=(",", ":")))
    return 0 if report["success"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
