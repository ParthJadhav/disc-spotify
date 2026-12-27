"""Exercise the real SSH upload and activation scripts in a private directory."""
from contextlib import redirect_stdout
import hashlib
import importlib.util
from io import StringIO
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

TOOL = Path(__file__).resolve().parents[2] / "tools/device/ui_hotreplace.py"
SPEC = importlib.util.spec_from_file_location("ui_hotreplace", TOOL)
handoff = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(handoff)
RUN = subprocess.run
STAGE = ".disc-ui-hotreplace-test"
OLD = b"old" * 32768
NEW = b"new" * 32768

# Only the file operations run for real. Replace process checks, signals, the
# watcher and both launch paths. No target path, process or network is needed.
STUB = r'''
id() { echo 0; }
ls() { command ls "$@" | awk 'NR==1 && /^d|^-/ {sub(/[@+]$/, "", $1); $3=0; $4=0} {print}'; }
sha256sum() { shasum -a 256 "$@"; }
readlink() { echo "$live"; }
old_ui() { :; }
old_environment() { :; }
old_bindings_ready() { [ "$mode" != bindings ]; }
cp() {
    if [ "$mode" = backup ]; then echo partial >"$2"; return 1; fi
    command cp "$@"
}
printf() {
    if [ "$mode" = full ] && [ "${2:-}" = "${receipt:-unset}" ]; then return 1; fi
    command printf "$@"
}
audio_helper_ready() { :; }
art_decoder_ready() { :; }
watcher() { :; }
proc_state() { echo "$state"; }
state=S
signal() {
    echo "$1" >>calls
    if [ "$1" = -STOP ]; then
        state=T
        if [ "$mode" = changed ]; then echo wrong >"$live"; fi
        if [ "$mode" = replaced ]; then cp "$live" "$live.moved" && mv "$live.moved" "$live"; fi
    fi
}
ui_live() { :; }
alive() { [ "$mode" = late ] && [ "$1" = 9000020 ]; }
retire() { echo retire >>calls; }
launch() {
    echo "launch $2 $3" >>calls
    echo "9000020 11" >"$stage/launch"
    new_pid=9000020 new_start=11
    if [ "$mode" = late ]; then launched=1; fi
    [ "$mode" = ok ] || [ "$mode" = plain ] || [ "${4:-}" = rollback ] || return 1
}
'''


class Handoff(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.base = Path(temporary.name).resolve()
        for name in ("data", "ram", "proc/9000010"):
            (self.base / name).mkdir(parents=True)
        (self.base / "proc/9000010/comm").write_text("mq_ui\n")
        self.live = self.base / "data/mq_ui"
        self.live.write_bytes(OLD)
        self.live.chmod(0o755)
        (self.base / "proc/9000010/exe").symlink_to(self.live)
        self.inode = self.live.stat().st_ino
        self.sent = 0

    def transport(self, argv, *, input=None, check, timeout, **kw):
        self.assertEqual(argv[0], "ssh")
        if "-O" in argv:
            return subprocess.CompletedProcess(argv, 0)
        body = argv[-1]
        if body == "command -v gunzip >/dev/null":
            return subprocess.CompletedProcess(argv, int(self.mode == "plain"))
        if body == "sh -s":
            if self.mode == "substitute":
                stage = self.base / "data" / STAGE
                stage.rename(self.base / "first")
                stage.mkdir(mode=0o700)
                (stage / "candidate").write_bytes(b"keep")
            body = input.decode().replace("kill -", "signal -")
            body = body.replace("command -v mq_ui", 'echo "$live"')
            body = body.replace("trap finish 0", STUB + "\nmode=" + self.mode + "\ntrap finish 0")
            self.assertIn("signal -STOP", body)
            input = None
        elif input:
            self.sent += len(input)
            if self.mode == "truncated":
                input = input[:len(input) // 2]
        body = (body.replace("/usr/data", "data").replace("/proc/", "proc/")
                .replace("/tmp/.disc-ui-hotreplace-", "ram/.disc-ui-hotreplace-")
                .replace("/tmp ]", "ram ]"))
        return RUN(["sh", "-c", 'sha256sum() { shasum -a 256 "$@"; }\n' + body],
                   input=input, check=check, cwd=self.base, timeout=timeout, **kw)

    def invoke(self, payload, mode="ok"):
        self.mode = mode
        binary = self.base / "ui"
        binary.write_bytes(payload)
        digest = hashlib.sha256(OLD).hexdigest()
        argv = ["tool", "--host", "root@fixture", "--control", "unused",
                "--stage", "/usr/data/" + STAGE, "--ui-comm", "mq_ui",
                "--ui-pid", "9000010", "--ui-start", "3", "--watcher-pid", "9000011",
                "--watcher-start", "4", "--binary", str(binary), "--execute",
                "--old-sha", digest, "--sha256", hashlib.sha256(payload).hexdigest(),
                "--old-audio-helper", "/tmp/old", "--old-audio-helper-sha256", digest,
                "--audio-helper", "/tmp/new", "--audio-helper-sha256", digest,
                "--art-decoder", "/tmp/art", "--art-decoder-sha256", digest,
                "--old-art-decoder", "/tmp/prev", "--old-art-decoder-sha256", digest]
        with patch.object(sys, "argv", argv), patch.object(handoff.subprocess, "run", self.transport):
            with redirect_stdout(StringIO()) as output:
                result = handoff.main()
        self.report = output.getvalue()
        return result

    def calls(self):
        return (self.base / "calls").read_text().splitlines()

    def assert_unchanged(self):
        self.assertEqual(self.live.read_bytes(), OLD)
        self.assertEqual(self.live.stat().st_ino, self.inode)
        self.assertFalse((self.base / "data" / STAGE).exists())
        self.assertFalse(list((self.base / "ram").iterdir()))
        self.assertEqual(self.sent, 0)

    def test_same_bytes_relaunch_with_new_bindings_without_upload_or_rewrite(self):
        self.assertEqual(self.invoke(OLD), 0)
        self.assertEqual(self.calls(), ["-STOP", "retire", "launch /tmp/new /tmp/art", "-CONT"])
        self.assert_unchanged()

    def test_same_bytes_relaunch_failure_restores_old_bindings(self):
        self.assertEqual(self.invoke(OLD, "reject"), 1)
        self.assertEqual(self.calls(), ["-STOP", "retire", "launch /tmp/new /tmp/art",
                                        "launch /tmp/old /tmp/prev", "-CONT"])
        self.assert_unchanged()

    def test_live_replacement_is_retired_before_rollback(self):
        self.assertEqual(self.invoke(OLD, "late"), 1)
        self.assertEqual(self.calls(), ["-STOP", "retire", "launch /tmp/new /tmp/art",
                                        "retire", "launch /tmp/old /tmp/prev", "-CONT"])
        self.assertIn("rollback=1", self.report)
        self.assert_unchanged()

    def test_changed_identity_after_watcher_stop_refuses_retirement(self):
        self.assertEqual(self.invoke(OLD, "changed"), 1)
        self.assertEqual(self.calls(), ["-STOP", "-CONT"])
        self.assertEqual(self.live.read_bytes(), b"wrong\n")

    def test_identical_substitute_inode_fails_after_watcher_stop(self):
        self.assertEqual(self.invoke(OLD, "replaced"), 1)
        self.assertEqual(self.calls(), ["-STOP", "-CONT"])
        self.assertNotEqual(self.live.stat().st_ino, self.inode)

    def test_name_collision_leaves_another_handoff_alone(self):
        for folder, payload in (("ram", OLD), ("data", NEW)):
            with self.subTest(folder=folder):
                stage = self.base / folder / STAGE
                stage.mkdir()
                for name in ("launch", "candidate"):
                    (stage / name).write_bytes(b"keep")
                self.assertEqual(self.invoke(payload), 1)
                for name in ("launch", "candidate"):
                    self.assertEqual((stage / name).read_bytes(), b"keep")
                self.assertFalse((self.base / "calls").exists())

    def test_new_binary_still_replaces_live_and_preserves_backup(self):
        self.assertEqual(self.invoke(NEW), 0)
        self.assertEqual(self.live.read_bytes(), NEW)
        self.assertEqual((self.base / "data" / STAGE / "previous").read_bytes(), OLD)
        self.assertGreater(self.sent, 0)
        self.assertLess(self.sent, len(NEW))

    def test_partial_transfer_leaves_no_stage_and_never_stops_watcher(self):
        self.assertNotEqual(self.invoke(NEW, "truncated"), 0)
        self.assertEqual(self.live.read_bytes(), OLD)
        self.assertFalse((self.base / "data" / STAGE).exists())
        self.assertFalse((self.base / "calls").exists())

    def test_another_stage_after_upload_is_not_removed(self):
        self.assertEqual(self.invoke(NEW, "substitute"), 1)
        self.assertIn("failure=upload_changed", self.report)
        self.assertEqual((self.base / "data" / STAGE / "candidate").read_bytes(), b"keep")
        self.assertFalse((self.base / "calls").exists())

    def test_unwritable_launch_receipt_never_retires_old_ui(self):
        self.assertEqual(self.invoke(OLD, "full"), 1)
        self.assertIn("failure=launch_receipt", self.report)
        self.assertFalse((self.base / "calls").exists())
        self.assert_unchanged()

    def test_pre_activation_rejection_discards_only_new_upload(self):
        for mode in ("bindings", "backup", "full", "changed"):
            with self.subTest(mode=mode):
                self.assertEqual(self.invoke(NEW, mode), 1)
                self.assertFalse((self.base / "data" / STAGE).exists())
                if mode == "changed":
                    self.assertEqual(self.calls(), ["-STOP", "-CONT"])
                else:
                    self.assertFalse((self.base / "calls").exists())

    def test_uncompressed_upload_still_works_without_gunzip(self):
        self.assertEqual(self.invoke(NEW, "plain"), 0)
        self.assertEqual(self.sent, len(NEW))
        self.assertEqual(self.live.read_bytes(), NEW)

    def test_replacement_launch_failure_restores_binary_and_bindings(self):
        self.assertEqual(self.invoke(NEW, "reject"), 1)
        self.assertEqual(self.live.read_bytes(), OLD)
        self.assertEqual(self.calls(), ["-STOP", "retire", "launch /tmp/new /tmp/art",
                                        "launch /tmp/old /tmp/prev", "-CONT"])
