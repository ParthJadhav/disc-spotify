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

TRIAL_SCRIPTS = HERE / "trial"
INSPECT = (TRIAL_SCRIPTS / "inspect.sh").read_text()
RECONCILE = (TRIAL_SCRIPTS / "reconcile.sh").read_text()
RELEASE = (TRIAL_SCRIPTS / "release-native.sh").read_text()
RELEASE_UI = (TRIAL_SCRIPTS / "release-ui.sh").read_text()

# Distinguish an absent process from a changed installation or binding.
# These codes belong to INSPECT only. Other scripts reuse exit statuses.
INSPECTION_ERRORS = {
    2: "unexpected_installation", 3: "duplicate_process", 4: "missing_process",
    5: "unexpected_owner", 6: "unexpected_executable", 7: "unexpected_ui_binding",
}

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
    if args.action == "run" and not player.valid_query(args.search):
        p.error("use a public query of 1–96 printable bytes with no outer spaces")
    return args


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


def is_counter(value):
    return type(value) is int and 0 <= value < 2**32


def packet_detail(data):
    """Keep only counters from a helper that can locate its peak interval."""
    fields = ("max_gap_packet", "padded_stop_gap_us", "over_100_ms")
    options = ("keepalives", "max_keepalive_us", "keepalive_error", "max_after_keepalive_us")
    result = {key: data.get(key) for key in fields}
    if any(key in data for key in options):
        result.update((key, data.get(key)) for key in options)
    if not all(is_counter(v) for v in result.values()):
        return None
    if result["max_gap_packet"] < 2:
        return None
    # Newer services fill missing counters from older helpers with zeros.
    # A peak position alone does not establish OPTIONS instrumentation.
    if not any(result.get(key) for key in options):
        return {key: result[key] for key in fields}
    return result


SELECT = "disc_select_first_pcm_v1"
SENDER = "disc_sender_timing_v1"
TIMING_FIELDS = {
    SELECT: ("select_ms", "metadata_ms", "key_ms", "stream_ms", "load_first_pcm_ms"),
    SENDER: ("packets", "max_gap_us", "over_30_ms"),
    "disc_audio_wait_v1": ("wait_us",),
}
OPTIONAL_STAGES = ("resolve_ms", "before_prepare_ms", "stop_ms", "scratch_ms", "load_decoded_ms", "pacer_ms")


def timing_counters(event, data):
    """Only allow named, bounded integers out of a private diagnostic."""
    values = {key: data[key] for key in TIMING_FIELDS[event]}
    if not all(is_counter(v) for v in values.values()):
        return None
    if event == SELECT:
        values.update((k, data[k]) for k in OPTIONAL_STAGES if is_counter(data.get(k)))
    return {"event": event, **values}


def attach_receiver_timings(starts, stops):
    """Only compare complete pairs. Older helpers may lack packet details."""
    if len(starts) != 2 or len(stops) != 2 or not all(starts):
        return
    have_details = all(detail for _, detail in stops)
    for clock, (sender, detail) in zip(starts, stops):
        sender["receiver_ms"] = clock
        if have_details:
            sender["packet_detail"] = detail


def timings(raw):
    """A truncated or interrupted trace can still supply anonymous counters."""
    lines = raw.splitlines()
    complete = len(lines) < 20
    result, starts, stops = [], [], []
    for line in lines[-20:]:
        try:
            obj = json.loads(line)
            event = obj["event"]
            state = obj.get("state")
            if event == "disc_managed_helper_report_v1":
                # A flush, fault or malformed START has no clock. Keep its
                # place so the next STOP cannot match an earlier START.
                if type(state) is not int or state not in (1, 4, 6):
                    starts.append(receiver_clock(obj))
                continue
            data = obj.get("sender", obj) if event == SENDER else obj
            row = timing_counters(event, data)
            if row is not None:
                result.append(row)
            if event == SENDER:
                if row is None or type(state) is not int or state != 4 or len(starts) != len(stops) + 1:
                    complete = False
                else:
                    stops.append((row, packet_detail(data)))
        except (KeyError, TypeError, ValueError, RecursionError):
            # Includes unrecognized events, dropped logs and sender faults.
            complete = False

    if complete and len(result) <= 16:
        attach_receiver_timings(starts, stops)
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
        report = {}
        player.qualify(report, self.host, self.control, args.seconds, row,
                       watch=self.watch if self.profile else None)
        return report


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
