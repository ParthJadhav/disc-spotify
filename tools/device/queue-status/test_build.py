"""The complete trial controller with a simulated DISC and real local receipts."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import check_build as trial


def digest(data):
    return hashlib.sha256(data).hexdigest()


OLD = b"original fixture"
BASE = dict(native="1" * 64, helper="2" * 64, ui=digest(OLD), art="3" * 64)
INSTANCE = "4" * 32


class Device:
    def __init__(self):
        self.calls = []
        self.live = dict(BASE, boot="5" * 64, source="base", binding="base")
        self.phase = "idle"
        self.generation = 0
        self.fault = None

    def snapshot(self, label):
        return self.live.copy()

    def original(self):
        return OLD

    def quiet(self, ticket):
        queue = dict(kind="none" if self.phase == "idle" else "radio", instance_id=INSTANCE,
                     generation=self.generation, epoch=1, current=dict(duration_ms=120000))
        trial.require_quiet(dict(phase=self.phase, generation=self.generation,
                                 control_pending=False, load_pending=False, sink_running=False),
                            queue, ticket)

    def observe(self, phase, selection=None):
        if self.phase != phase:
            raise trial.Refused("unexpected_playback")
        return {"pcm_delta": 0}

    def native(self, label, binaries=None, expected=None):
        if binaries:
            self.calls.append("stage")
            self.live.update(source="ram", native=digest(binaries["native"].read_bytes()),
                             helper=digest(binaries["helper"].read_bytes()))
            if self.fault == "after_stage":
                raise trial.Refused("native_uncertain")
        else:
            self.calls.append("restore")
            self.phase, self.generation = "idle", 0
            self.live.update(source="base", native=BASE["native"], helper=BASE["helper"])

    def ui(self, label, path):
        self.calls.append("bind-" + self.live["source"])
        self.live.update(binding=self.live["source"], ui=digest(path.read_bytes()))
        if self.fault == "binding" and self.live["source"] == "ram":
            raise trial.Refused("ui_uncertain")

    def prepare(self, args):
        return (INSTANCE, 7, 0, 1, 120000)

    def play(self, args, row):
        self.calls.append("qualify")
        self.generation = 2
        self.phase = "stopped"
        if self.fault == "boot":
            self.live["boot"] = "6" * 64
        if self.fault == "foreign":
            self.live["native"] = "7" * 64
        if self.fault == "playing":
            self.phase = "playing"
        if self.fault == "later":
            self.generation += 1
        if self.fault == "paused":
            self.phase = "paused"
        if self.fault:
            raise trial.Refused("failed_paused")
        return {"stopped": True}

    def cleanup(self, label, helper):
        self.calls.append("cleanup")

    def timings(self, label):
        return []


class BuildCheck(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.build = self.root / "build"
        self.work = self.root / "recovery"
        self.device = Device()
        for role, name in trial.BINARIES.items():
            d = self.build / role
            d.mkdir(parents=True)
            data = (name + "-fixture").encode()
            (d / name).write_bytes(data)
            (d / ("build-" + role + ".json")).write_text(json.dumps(
                {"commit": "8" * 40, "sha256": {name: digest(data)}}))
        self.args = trial.parse(["run", str(self.work), "--with-ui", "--search", "PUBLIC_TEST",
                                 "--select-row", "2"])
        self.patcher = patch.object(trial, "BUILD", self.build)
        self.patcher.start()
        self.addCleanup(self.patcher.stop)

    def test_success_requires_original_service_bindings_and_idle(self):
        result = trial.execute(self.args, self.device)
        self.assertTrue(result["success"])
        self.assertTrue(result["restored"])
        self.assertEqual(self.device.calls, ["stage", "bind-ram", "qualify", "restore", "bind-base", "cleanup"])
        self.assertEqual(self.device.live["ui"], BASE["ui"])
        self.assertFalse((self.work / "original-ui").exists())
        self.assertNotIn(INSTANCE, json.dumps(result))
        self.assertNotIn("PUBLIC_TEST", json.dumps(result))

    def test_native_only_uses_original_bytes_for_both_bindings(self):
        self.args.with_ui = False
        (self.build / "ui" / trial.BINARIES["ui"]).unlink()
        result = trial.execute(self.args, self.device)
        self.assertEqual(result["build"]["ui"], BASE["ui"][:12])
        self.assertTrue(result["success"])

    def test_recovery_fails_closed_before_using_a_changed_backup(self):
        self.device.fault = "playing"
        trial.execute(self.args, self.device)
        self.device.phase = "paused"
        (self.work / "original-ui").write_bytes(b"unexpected")
        result = trial.execute(trial.parse(["restore", str(self.work)]), self.device)
        self.assertFalse(result["success"])
        self.assertNotIn("restore", self.device.calls)

    def test_other_queue_or_duration_is_not_the_trial(self):
        pb = dict(phase="paused", generation=2, load_pending=False, control_pending=False, sink_running=False)
        q = dict(instance_id=INSTANCE, epoch=1, generation=2, kind="radio", current=dict(duration_ms=120000))
        ticket = trial.selection_ticket(INSTANCE, 120000)
        trial.require_quiet(pb, q, ticket)
        for delta in [dict(epoch=2), dict(instance_id="f" * 32), dict(kind="album"),
                      dict(generation=1), dict(current=dict(duration_ms=140000))]:
            with self.subTest(delta=delta), self.assertRaises(trial.Refused):
                trial.require_quiet(pb, dict(q, **delta), ticket)

    def test_invalid_build_receipt_prevents_all_writes(self):
        (self.build / "native" / trial.BINARIES["native"]).write_bytes(b"other")
        result = trial.execute(self.args, self.device)
        self.assertFalse(result["success"])
        self.assertEqual(self.device.calls, [])

    def test_diagnostic_projection_includes_only_bounded_numbers(self):
        raw = b'\n'.join([
            b'{"event":"disc_audio_wait_v1","wait_us":61000,"private":"discard"}',
            b'{"event":"disc_sender_timing_v1","sender":{"packets":200,"max_gap_us":50000,"over_30_ms":1}}',
            b'not json', b'[]', b'{"event":"disc_audio_wait_v1","wait_us":false}',
            b'{"event":"disc_audio_wait_v1","wait_us":-1}',
            b'{"event":"disc_audio_wait_v1","wait_us":"private"}',
            b'{"event":"disc_audio_wait_v1","wait_us":4294967296}',
            b'{"event":"unsupported","data":64}',
        ])
        self.assertEqual(trial.timings(raw), [
            dict(event="disc_audio_wait_v1", wait_us=61000),
            dict(event="disc_sender_timing_v1", packets=200, max_gap_us=50000, over_30_ms=1)])

    def test_initial_active_player_is_never_replaced(self):
        self.device.phase = "playing"
        self.assertFalse(trial.execute(self.args, self.device)["success"])
        self.assertEqual(self.device.calls, [])

    def test_risky_failures_keep_private_recovery_copy(self):
        for mode in ("boot", "foreign", "playing", "later"):
            with self.subTest(mode=mode):
                self.args.directory = self.root / mode
                self.device = Device()
                self.device.fault = mode
                result = trial.execute(self.args, self.device)
                self.assertFalse(result["success"])
                self.assertFalse(result["restored"])
                self.assertNotIn("restore", self.device.calls)
                self.assertEqual((self.args.directory / "original-ui").read_bytes(), OLD)

    def test_failed_check_restores_without_marking_pass(self):
        for mode in ("paused", "binding", "after_stage"):
            with self.subTest(mode=mode):
                self.args.directory = self.root / mode
                self.device = Device()
                self.device.fault = mode
                result = trial.execute(self.args, self.device)
                self.assertFalse(result["success"])
                self.assertTrue(result["restored"], result)
                self.assertEqual(self.device.calls.count("restore"), 1)

    def test_recovery_rechecks_ownership_and_never_replays(self):
        self.device.fault = "playing"
        trial.execute(self.args, self.device)
        retry = trial.parse(["restore", str(self.work)])
        self.assertFalse(trial.execute(retry, self.device)["success"])
        self.device.phase = "paused"
        self.assertTrue(trial.execute(retry, self.device)["success"])
        self.assertEqual(self.device.calls.count("qualify"), 1)
        self.assertEqual(self.device.calls.count("restore"), 1)


class Retirement(unittest.TestCase):
    def test_release_never_unlinks_live_or_unrecognized_stages(self):
        label = "trial_0000000000000001"
        for mode in ("bound", "running", "changed", "other", "stopped"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                stage = root / "tmp/disc-dev" / label
                stage.mkdir(parents=True)
                (stage / "disc-audio").write_bytes(b"other" if mode == "changed" else b"fixture")
                if mode != "other":
                    (stage / "restore-init").touch()
                proc = root / "proc/100"
                proc.mkdir(parents=True)
                (proc / "exe").symlink_to(f"tmp/disc-dev/{label}/disc-audio"
                                          if mode == "running" else "/usr/data/mq_ui")
                env = f"DISC_AUDIO_HELPER_PATH=tmp/disc-dev/{label}/disc-audio\0" if mode == "bound" else ""
                (proc / "environ").write_text(env)
                script = trial.RELEASE.replace("/tmp/disc-dev", "tmp/disc-dev").replace("/proc/", "proc/")
                result = subprocess.run(["sh", "-s", "--", label, digest(b"fixture")], cwd=root,
                                        input=script, capture_output=True, text=True, timeout=3)
                self.assertEqual(result.returncode == 0, mode == "stopped", result)
                self.assertEqual((stage / "disc-audio").exists(), mode != "stopped")
