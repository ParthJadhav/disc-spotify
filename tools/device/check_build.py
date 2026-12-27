"""Try a MIPS build from RAM, play two short windows, then restore the base install."""
import argparse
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
DIGEST = re.compile("[0-9a-f]{64}")
LABEL = re.compile("trial_[0-9a-f]{16}")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def require(condition, reason):
    if not condition:
        raise Refused(reason)


def selection_ticket(instance, duration):
    return sha(f"{instance}:{duration}".encode("ascii"))


def require_quiet(playback, queue, ticket):
    """Only retire an empty player or the exact trial's single selection."""
    phase, generation = playback["phase"], playback["generation"]
    require(not any(playback[k] for k in ("load_pending", "control_pending", "sink_running")),
            "playback_busy")
    if phase == "idle" and generation == 0 and queue["kind"] == "none":
        return
    require(phase in ("paused", "stopped") and generation in (1, 2) and
            queue["generation"] == generation and queue["kind"] == "radio" and queue["epoch"] == 1 and
            ticket == selection_ticket(queue["instance_id"], queue["current"]["duration_ms"]),
            "unowned_playback")


def stage_build(work, with_ui):
    files = {}
    for role, name in BINARIES.items():
        if role == "ui" and not with_ui:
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
    require(all(current[key] == record[source][key] for key in ("native", "helper")) and
            current["art"] == record["base"]["art"] and
            current["ui"] in (record["base"]["ui"], record["ram"]["ui"]), "build_changed")


def matched(record, current, source):
    verify(record, current)
    return (current["source"] == source == current["binding"] and
            current["ui"] == record[source]["ui"])


def save_record(directory, record):
    temporary = directory / "receipt.new"
    with temporary.open("x") as handle:
        json.dump(record, handle)
        handle.flush()
        os.fsync(handle.fileno())
    temporary.replace(directory / "receipt.json")


def restore(device, directory, record, report):
    label = record["label"]
    require(LABEL.fullmatch(label), "invalid_label")
    original = directory / "original-ui"
    require(not original.is_symlink() and sha(original.read_bytes()) == record["base"]["ui"],
            "invalid_backup")
    current = device.snapshot(label)
    verify(record, current)
    if current["source"] == "ram":
        device.quiet(record["ticket"])
        device.native(label)
        current = device.snapshot(label)
        verify(record, current)
    require(current["source"] == "base", "restore_incomplete")
    if not matched(record, current, "base"):
        device.quiet(None)
        device.ui(label + "_return", original)
    require(matched(record, device.snapshot(label), "base"), "restore_incomplete")
    device.cleanup(label, record["ram"]["helper"])
    report["installed"] = device.observe("idle")
    require(matched(record, device.snapshot(label), "base"), "restore_incomplete")
    report["restored"] = True
    original.unlink()


def run(device, args, work, report):
    directory = args.directory
    files = stage_build(work, args.with_ui)
    label = "trial_" + os.urandom(8).hex()
    initial = device.snapshot(label)
    require(initial["source"] == initial["binding"] == "base", "base_install_required")
    report["before"] = device.observe("idle")
    original = directory / "original-ui"
    data = device.original()
    require(0 < len(data) <= 16 * 1024 * 1024 and sha(data) == initial["ui"], "invalid_backup")
    with original.open("xb") as handle:
        handle.write(data)
        handle.flush()
        os.fsync(handle.fileno())
    files.setdefault("ui", original)
    base = {key: initial[key] for key in ("ui", "native", "helper", "art")}
    ram = {key: sha(path.read_bytes()) for key, path in files.items()}
    record = dict(label=label, boot=initial["boot"], base=base, ram=ram, ticket=None)
    report["build"] = {role: digest[:12] for role, digest in ram.items()}
    save_record(directory, record)
    require(matched(record, device.snapshot(label), "base"), "base_changed")
    device.quiet(None)
    try:
        device.native(label, files, base["native"])
        current = device.snapshot(label)
        verify(record, current)
        require(current["source"] == "ram", "unexpected_owner")
        device.quiet(None)
        device.ui(label, files["ui"])
        require(matched(record, device.snapshot(label), "ram"), "unexpected_owner")
        report["candidate"] = device.observe("idle")
        row = device.prepare(args)
        require(row[2] == 0, "unexpected_playback")
        record["ticket"] = selection_ticket(row[0], row[4])
        save_record(directory, record)
        report["playback"] = device.play(args, row)
        require(matched(record, device.snapshot(label), "ram"), "unexpected_owner")
        report["timings"] = device.timings(label)
    finally:
        try:
            restore(device, directory, record, report)
        except ERRORS as error:
            report["restore_error"] = reason(error)


ERRORS = (Refused, OSError, ValueError, TypeError, KeyError, OverflowError, IndexError,
          StopIteration, RecursionError, subprocess.SubprocessError, KeyboardInterrupt)


def reason(error):
    # SSH stderr and server responses can contain private data.
    return str(error) if isinstance(error, Refused) else "operation_failed"


def execute(args, device):
    report = dict(event="disc_build_check_v1", success=False, restored=False)
    try:
        directory = args.directory
        require(directory.is_absolute() and not directory.is_symlink(), "private_directory_required")
        args.directory = directory = directory.resolve()
        require(directory != ROOT and ROOT not in directory.parents, "outside_checkout_required")
        if args.action == "run":
            directory.mkdir(mode=0o700)
        st = directory.stat()
        require(stat.S_ISDIR(st.st_mode) and st.st_uid == os.getuid() and not st.st_mode & 0o077,
                "private_directory_required")
        with (directory / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            if args.action == "restore":
                restore(device, directory, json.loads((directory / "receipt.json").read_bytes()), report)
            else:
                with tempfile.TemporaryDirectory(dir=directory) as work:
                    run(device, args, Path(work), report)
            report["success"] = report["restored"]
    except ERRORS as error:
        report["reason"] = reason(error)
    return report


def parse(argv):
    p = argparse.ArgumentParser(description=__doc__)
    commands = p.add_subparsers(dest="action", required=True)
    run = commands.add_parser("run", help="temporarily replace an idle base install and play audio")
    run.add_argument("directory", type=Path, help="new absolute private directory outside the checkout")
    run.add_argument("--search", required=True, help="public search phrase")
    run.add_argument("--select-row", type=int, choices=range(1, 21), required=True)
    run.add_argument("--seconds", type=int, choices=range(3, 11), default=3)
    run.add_argument("--with-ui", action="store_true", help="also test the built UI")
    recovery = commands.add_parser("restore", help="finish an interrupted restore, without playback")
    recovery.add_argument("directory", type=Path)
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
[ -n "$n" ] && [ -n "$h" ] && [ -n "$u" ] || exit 4
case "$(readlink "$n/exe")" in
  "$base/disc-resident-service")
    source=base
    root=$base
    [ ! -e "$run/native.stop" ] && [ -f "$run/native.owner" ] || exit 5
    read -r pid start inode < "$run/native.owner"
    [ "$n" = "/proc/$pid" ] && [ "$(cat "$run/native.pid")" = "$pid" ] &&
    [ "$(ls -diL "$n/exe" | awk '{print $1}')" = "$inode" ] &&
    [ "$(awk '{sub(/^.*\) /,"");print $20}' "$n/stat")" = "$start" ] || exit 5;;
  "$d/disc-resident-service")
    source=ram
    root=$d
    [ ! -L /tmp/disc-dev ] && [ ! -L "$d" ] && [ -f "$d/restore-init" ] &&
    [ "$n" = "/proc/$(cat "$d/native.pid")" ] || exit 5;;
  *) exit 5;;
esac
[ "$n/exe" -ef "$root/disc-resident-service" ] &&
[ "$h/exe" -ef "$root/disc-audio" ] && [ "$u/exe" -ef /usr/data/mq_ui ] || exit 6
value() { tr '\000' '\n' < "$u/environ" | sed -n "s/^$1=//p"; }
case "$(value DISC_AUDIO_HELPER_PATH)" in
  "$alias/disc-audio") binding=base;;
  "$d/disc-audio") binding=ram;;
  *) exit 7;;
esac
[ "$(value DISC_SPOTIFY_ARTDEC_PATH)" = "$alias/diskos-artdec" ] || exit 7
echo "$source $binding"
for file in /proc/sys/kernel/random/boot_id "$n/exe" "$h/exe" "$u/exe" "$base/diskos-artdec"; do
    sha256sum "$file" | cut -d' ' -f1
done
"""

# run-native --restore retains the helper until the UI has been rebound.
# Remove only this run's known files after checking all live references.
RELEASE = r"""
set -eu
d=/tmp/disc-dev/$1
[ ! -L /tmp/disc-dev ] && [ ! -L "$d" ] && [ ! -e /tmp/disc-dev/.upload ] || exit 2
[ -d "$d" ] || exit 0
[ ! -e "$d/disc-resident-service" ] && [ -f "$d/restore-init" ] &&
[ "$(sha256sum "$d/disc-audio" | cut -d' ' -f1)" = "$2" ] || exit 3
for p in /proc/[0-9]*; do
    case "$(readlink "$p/exe" 2>/dev/null)" in
      "$d/"*) exit 4;;
      /usr/data/mq_ui) if tr '\000' '\n' < "$p/environ" | grep -Fq "$d/"; then exit 4; fi;;
    esac
done
rm -f "$d/disc-audio" "$d/native.exit" "$d/native.pid" "$d/native.stderr" "$d/native.stdout" "$d/restore-init"
rmdir "$d"
"""


def parse_snapshot(raw):
    fields = raw.decode("ascii").split()
    require(len(fields) == 7 and all(k in ("base", "ram") for k in fields[:2]) and
            all(DIGEST.fullmatch(value) for value in fields[2:]), "invalid_snapshot")
    return dict(zip(("source", "binding", "boot", "native", "helper", "ui", "art"), fields))


def timings(raw):
    """Older builds can lack these events. Never print raw diagnostic fields."""
    fields = {"disc_select_first_pcm_v1": ("select_ms", "metadata_ms", "key_ms",
                                         "resolve_ms", "stream_ms", "load_first_pcm_ms"),
              "disc_sender_timing_v1": ("packets", "max_gap_us", "over_30_ms"),
              "disc_audio_wait_v1": ("wait_us",)}
    result = []
    for line in raw.splitlines()[-16:]:
        try:
            obj = json.loads(line)
            event = obj["event"]
            data = obj.get("sender", obj) if event == "disc_sender_timing_v1" else obj
            values = {key: data[key] for key in fields[event]}
            if all(type(v) is int and 0 <= v < 2 ** 32 for v in values.values()):
                result.append(dict(event=event, **values))
        except (KeyError, TypeError, ValueError, RecursionError):
            continue
    return result


class Device:
    def __init__(self, host, control):
        self.host, self.control = host, control

    def shell(self, script, *args, timeout=12):
        proc = subprocess.run(["ssh", "-T", "-S", self.control, "-o", "BatchMode=yes",
                               "-o", "ProxyCommand=false", "-o", "ConnectTimeout=5",
                               self.host, "sh", "-s", "--", *args], input=script.encode(),
                              capture_output=True, timeout=timeout)
        if proc.returncode == 255:
            raise Refused("ssh_failed")
        require(not proc.returncode, "device_refused")
        return proc.stdout

    def snapshot(self, label):
        require(LABEL.fullmatch(label), "invalid_label")
        return parse_snapshot(self.shell(INSPECT, label))

    def cleanup(self, label, helper):
        require(LABEL.fullmatch(label) and DIGEST.fullmatch(helper), "invalid_receipt")
        self.shell(RELEASE, label, helper)

    def timings(self, label):
        require(LABEL.fullmatch(label), "invalid_label")
        return timings(self.shell(r"""
file=/tmp/disc-dev/$1/native.stderr
[ -f "$file" ] && [ ! -L "$file" ] || exit 0
grep -E 'disc_(select_first_pcm|sender_timing|audio_wait)_v1' "$file" | tail -16 | cut -c1-2048
""", label))

    def original(self):
        return self.shell("head -c 16777217 /usr/data/mq_ui\n", timeout=60)

    def launch(self, tool, *args):
        proc = subprocess.run([HERE / tool, *args], env=dict(os.environ, DISC_RUN="/tmp/disc-spotify-app"),
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=180)
        require(not proc.returncode, "native_handoff" if tool == "run-native.sh" else "ui_handoff")

    def native(self, label, binaries=None, expected=None):
        if binaries is None:
            self.launch("run-native.sh", "--restore", label)
        else:
            self.launch("run-native.sh", "--from-idle", expected, label, binaries["native"], binaries["helper"])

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

        # Permit the installed supervisor a short interval to reopen the
        # saved session. Never wait out someone else's active playback.
        deadline = time.monotonic() + 35
        while True:
            state = read("status")["state"]
            pb = state["playback"]
            require(pb["phase"] in ("idle", "paused", "stopped"), "unowned_playback")
            if not (state["busy"] or state["load_queued"] or state.get("reconnecting")):
                break
            require(time.monotonic() < deadline, "service_not_ready")
            time.sleep(0.4)
        queue = read("queue_status")["queue"]
        require(not queue["pending"], "queue_changed")
        require_quiet(pb, queue, ticket)

    def observe(self, phase, selection=None):
        return player.observe(self.host, self.control, phase, 3, selection=selection)

    def prepare(self, args):
        return player.search_row(self.host, self.control, args.search, args.select_row - 1,
                                 2 * args.seconds + 10)

    def play(self, args, row):
        raw = player.run_probe(self.host, self.control, args.seconds, mode="qualify", args=row)
        public, generation, epoch = player.qualification(raw, args.seconds, row[2])
        public["post_stop"] = self.observe("stopped", (row[0], generation, epoch))
        return public


def main():
    args = parse(sys.argv[1:])
    host, control = os.environ.get("DISC_HOST", ""), os.environ.get("DISC_CONTROL", "")
    if not re.fullmatch(r"root@[a-zA-Z0-9.-]+", host) or not control:
        sys.exit("Set DISC_HOST to root@host and DISC_CONTROL to its authenticated SSH master.")
    report = execute(args, Device(host, control))
    print(json.dumps(report, separators=(",", ":")))
    return 0 if report["success"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
