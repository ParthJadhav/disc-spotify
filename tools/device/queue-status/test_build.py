"""The complete trial controller with a simulated DISC and real local receipts."""
import fcntl
import hashlib
import json
from pathlib import Path
import re
import shutil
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
ROW = dict(title="Example", artist="Fixture", duration_ms=120000)


class Device:
    def __init__(self):
        self.calls = []
        self.instance = INSTANCE
        self.live = dict(BASE, boot="5" * 64, source="base", binding="base")
        self.phase = "idle"
        self.ui_identity = (701, 87654321)
        self.generation = 0
        self.fault = None
        self.stages = []

    def snapshot(self, label, *, recovering=False, service_only=False):
        return self.live.copy()

    def original(self):
        return OLD

    def quiet(self, ticket):
        queue = dict(kind="none" if self.phase == "idle" else "radio", instance_id=self.instance,
                     generation=self.generation, epoch=1, current=ROW)
        trial.require_quiet(dict(phase=self.phase, generation=self.generation,
                                 control_pending=False, load_pending=False, sink_running=False),
                            queue, ticket)

    def observe(self, phase, selection=None):
        if self.phase != phase:
            raise trial.Refused("unexpected_playback")
        return {"pcm_delta": 0}

    def reconcile(self, label, boot, base):
        trial.require(self.live["boot"] == boot, "different_boot")

    def native(self, label, boot, binaries=None, expected=None, installed_helper=None):
        if binaries:
            self.calls.append("stage")
            self.live.update(source="ram", native=digest(binaries["native"].read_bytes()))
            if installed_helper:
                trial.require(set(binaries) == {"native"} and installed_helper == self.live["helper"],
                              "unexpected_helper")
            else:
                self.live.update(helper=digest(binaries["helper"].read_bytes()))
            if self.fault == "after_stage":
                raise trial.Refused("native_uncertain")
        else:
            self.calls.append("restore")
            self.phase, self.generation = "idle", 0
            self.live.update(source="base", native=BASE["native"], helper=BASE["helper"])

    def ui(self, label, path):
        self.stages.append(label)
        if self.fault == "lost_return" and self.live["source"] == "base":
            raise trial.Refused("lost_return")
        self.calls.append("bind-" + self.live["source"])
        self.live.update(binding=self.live["source"], ui=digest(path.read_bytes()))
        if self.fault == "binding" and self.live["source"] == "ram":
            raise trial.Refused("ui_uncertain")

    def prepare(self, args):
        return (INSTANCE, 7, 0, 1, 120000), ROW

    def check_space(self, original, replacement):
        if self.fault == "space":
            raise trial.Refused("insufficient_userdata")

    def release_ui(self, stage, original, replacement):
        pass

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
        if self.fault in ("paused", "resume_refused"):
            self.phase = "paused"
            if self.fault == "resume_refused":
                raise trial.Refused("resume_refused")
        if self.fault == "refused":
            self.phase = "paused"
            raise trial.Refused("refused")
        if self.fault:
            raise trial.Refused("failed_paused")
        return {"stopped": True}

    def cleanup(self, label, boot):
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

    def series_run(self, name, *, row=None, duration=120000, instance=INSTANCE, **changes):
        args = trial.parse(["run", str(self.root / name), "--series", str(self.root),
                            "--search", "PUBLIC_TEST", "--select-row", "2"])
        vars(args).update(changes)
        self.device = Device()
        self.device.instance = instance
        identity = dict(ROW, uri="spotify:track:" + "A" * 22)
        identity.update(row or {})
        self.device.prepare = lambda _: ((instance, 7, 0, 1, duration), identity)
        return trial.execute(args, self.device)

    def test_series_matches_the_same_public_track_across_service_instances(self):
        first = self.series_run("baseline")
        second = self.series_run("next", instance="6" * 32)
        self.assertTrue(first["success"] and second["success"])
        self.assertRegex(first["workload_id"], "^[0-9a-f]{64}$")
        self.assertEqual(first["workload_id"], second["workload_id"])
        self.assertEqual(first["requested_seconds"], 3)
        record = self.root / trial.SERIES_FILE
        self.assertEqual(record.stat().st_mode & 0o777, 0o600)
        data = record.read_bytes() + json.dumps(first).encode() + (self.root / "baseline/receipt.json").read_bytes()
        for private in ("PUBLIC_TEST", "Example", "Fixture", "spotify:track:", INSTANCE):
            self.assertNotIn(private.encode(), data)
        other = self.root / "other"
        other.mkdir(mode=0o700)
        self.assertNotEqual(first["workload_id"], self.series_run("new", series=other)["workload_id"])

    def test_series_rejects_changed_query_window_row_or_instrumentation_before_staging(self):
        self.assertTrue(self.series_run("baseline")["success"])
        for i, option in enumerate((dict(search="OTHER"), dict(seconds=4), dict(select_row=1),
                                    dict(profile=True), dict(service_only=True))):
            result = self.series_run(f"changed-{i}", **option)
            self.assertEqual(result["reason"], "workload_changed")
            self.assertEqual(self.device.calls, [])

    def test_series_refuses_a_different_track_before_select_and_restores(self):
        self.assertTrue(self.series_run("baseline")["success"])
        for i, option in enumerate((dict(row={"uri":"spotify:track:" + "B" * 22}),
                                    dict(duration=121000), dict(row={"title":"Changed"}),
                                    dict(row={"artist":"Changed"}))):
            result = self.series_run(f"changed-{i}", **option)
            self.assertEqual(result["reason"], "workload_changed")
            self.assertTrue(result["restored"])
            self.assertNotIn("qualify", self.device.calls)
            self.assertNotIn("workload_id", result)
        self.assertTrue(self.series_run("again")["success"])

    def test_series_must_exist_before_the_trial_directory_is_created(self):
        new = self.root / "fresh"
        result = self.series_run("fresh", series=new)
        self.assertFalse(result["success"])
        self.assertEqual(self.device.calls, [])
        self.assertFalse(new.exists())
        loop = self.root / "PRIVATE"
        loop.symlink_to(loop)
        result = self.series_run("under-loop", series=loop / "child")
        self.assertFalse(result["success"])
        self.assertNotIn("PRIVATE", json.dumps(result))
        self.assertEqual(self.device.calls, [])

    def test_series_rejects_incomplete_identity_and_unsafe_or_busy_storage(self):
        for i, uri in enumerate(("", None, "spotify:episode:" + "A" * 22, "playlist")):
            result = self.series_run(f"bad-{i}", row={"uri":uri})
            self.assertEqual(result["reason"], "workload_unavailable")
            self.assertTrue(result["restored"])
            self.assertNotIn("qualify", self.device.calls)
        self.assertFalse((self.root / trial.SERIES_FILE).exists())
        shared = self.root / "public"
        shared.mkdir()
        shared.chmod(0o755)
        link = self.root / "link"
        link.symlink_to(self.root)
        for i, folder in enumerate((Path("."), link, shared, trial.ROOT)):
            self.assertFalse(self.series_run(f"unsafe-{i}", series=folder)["success"])
            self.assertEqual(self.device.calls, [])
        self.assertTrue(self.series_run("baseline")["success"])
        record = self.root / trial.SERIES_FILE
        with trial.workload_series(self.args, self.root):
            self.assertEqual(self.series_run("busy")["reason"], "series_busy")
            self.assertEqual(self.device.calls, [])
        record.write_bytes(b"PRIVATE")
        self.assertFalse(self.series_run("truncated")["success"])
        self.assertEqual(self.device.calls, [])
        self.assertEqual(record.read_bytes(), b"PRIVATE")
        record.unlink()
        record.symlink_to(self.root / "baseline/receipt.json")
        self.assertFalse(self.series_run("symlink")["success"])
        self.assertEqual(self.device.calls, [])

    def test_success_requires_original_service_bindings_and_idle(self):
        result = trial.execute(self.args, self.device)
        self.assertTrue(result["success"])
        self.assertTrue(result["restored"])
        self.assertNotIn("restore_step", result)
        self.assertEqual(self.device.calls, ["stage", "bind-ram", "qualify", "restore", "bind-base", "cleanup"])
        self.assertEqual(self.device.live["ui"], BASE["ui"])
        self.assertFalse((self.work / "original-ui").exists())
        self.assertNotIn(INSTANCE, json.dumps(result))
        self.assertNotIn("PUBLIC_TEST", json.dumps(result))

    def test_service_and_helper_use_original_ui_for_both_bindings(self):
        self.args.with_ui = False
        (self.build / "ui" / trial.BINARIES["ui"]).unlink()
        result = trial.execute(self.args, self.device)
        self.assertEqual(result["build"]["ui"], BASE["ui"][:12])
        self.assertTrue(result["success"])

    def service_trial(self):
        return trial.parse(["run", str(self.work), "--service-only", "--search", "PUBLIC_TEST",
                            "--select-row", "2"])

    def test_service_only_keeps_the_installed_files_and_never_rebinds(self):
        for role in ("helper", "ui"):
            (self.build / role / trial.BINARIES[role]).unlink()
        with patch.object(self.device, "original", side_effect=AssertionError("backup")):
            result = trial.execute(self.service_trial(), self.device)
        self.assertTrue(result["success"], result)
        self.assertIs(result["service_only"], True)
        for role in ("helper", "ui"):
            self.assertEqual(result["build"][role], BASE[role][:12])
        self.assertEqual(self.device.calls, ["stage", "qualify", "restore", "cleanup"])
        self.assertFalse((self.work / "original-ui").exists())
        self.assertEqual(json.loads((self.work / "receipt.json").read_bytes())["ui_stages"], [])

    def test_service_only_refuses_changed_binding_then_recovers_without_ui_work(self):
        def interrupted(*args):
            self.device.live["binding"] = "ram"
            raise trial.Refused("lost_connection")
        with patch.object(self.device, "play", interrupted):
            result = trial.execute(self.service_trial(), self.device)
        self.assertFalse(result["success"])
        self.assertFalse(result["restored"])
        self.assertEqual(self.device.calls, ["stage"])
        retry = trial.parse(["restore", str(self.work)])
        self.device.live["binding"] = "base"
        self.device.live["helper"] = "8" * 64
        self.assertFalse(trial.execute(retry, self.device)["success"])
        self.assertEqual(self.device.calls, ["stage"])
        self.device.live["helper"] = BASE["helper"]
        self.assertTrue(trial.execute(retry, self.device)["success"])
        self.assertEqual(self.device.calls, ["stage", "restore", "cleanup"])

    def test_service_only_refuses_restarted_ui_without_skipping_restoration(self):
        for early in (True, False):
            device = Device()
            args = self.service_trial()
            args.directory = self.work.with_name("restart-" + str(early))
            observe = device.observe

            def restarted(phase, selection=None):
                if ("stage" if early else "restore") in device.calls:
                    device.ui_identity = (701, 87654322)  # PID was recycled.
                return observe(phase, selection)

            with self.subTest(early=early), patch.object(device, "observe", restarted):
                result = trial.execute(args, device)
                self.assertTrue(result["restored"], result)
                self.assertFalse(result["success"])
                self.assertEqual(result["reason"], "ui_restarted")
                self.assertEqual("qualify" in device.calls, not early)
                self.assertEqual(device.calls[-2:], ["restore", "cleanup"])
                self.assertNotIn("8765432", json.dumps(result) + (args.directory / "receipt.json").read_text())

    def test_service_only_deployment_rejects_mixed_modes(self):
        self.assertTrue(trial.parse(["run", str(self.work), "--service-only", "--profile",
                                     "--search", "PUBLIC_TEST", "--select-row", "2"]).profile)
        with patch.object(sys, "stderr"), self.assertRaises(SystemExit):
            trial.parse(["run", str(self.work), "--with-ui", "--service-only", "--search", "PUBLIC_TEST",
                         "--select-row", "2"])

    def test_service_only_inspection_of_a_live_trial_uses_its_original_mode(self):
        self.device.fault = "playing"
        self.assertFalse(trial.execute(self.service_trial(), self.device)["restored"])
        args = trial.parse(["inspect", str(self.work)])
        def installed_helper(label, *, service_only=False):
            if self.device.live["source"] == "ram" and not service_only:
                raise trial.Refused("unexpected_executable")
            return self.device.live.copy()
        with patch.object(self.device, "snapshot", installed_helper):
            result = trial.execute(args, self.device)
        self.assertEqual(result["reason"], "trial_service_active")
        self.assertTrue(result["same_boot"])
        self.assertEqual(self.device.calls, ["stage", "qualify"])

    def test_service_only_launch_and_restore_bind_the_same_boot(self):
        device = trial.Device("example.invalid", "dummy")
        label, boot = "trial_" + "1" * 16, "2" * 64
        path = self.build / "native" / trial.BINARIES["native"]
        with patch.object(device, "launch") as launch:
            device.native(label, boot, {"native": path}, BASE["native"], installed_helper=BASE["helper"])
            launch.assert_called_once_with("run-native.sh", "--from-idle", BASE["native"],
                                           "--installed-helper", BASE["helper"], label, path, boot=boot)
            device.native(label, boot)
            launch.assert_called_with("run-native.sh", "--restore", label, boot=boot)

    def test_service_only_cannot_release_ui_stages_or_replace_the_helper(self):
        self.device.fault = "playing"
        result = trial.execute(self.service_trial(), self.device)
        self.assertFalse(result["restored"])
        retry = trial.parse(["restore", str(self.work)])
        self.device.phase = "paused"
        record = json.loads((self.work / "receipt.json").read_bytes())
        for altered in (dict(record, ui_stages=[record["label"] + "_" + "0" * 16]),
                        dict(record, ram=dict(record["ram"], helper="7" * 64))):
            trial.save_record(self.work, altered)
            with patch.object(self.device, "reconcile", side_effect=AssertionError):
                self.assertEqual(trial.execute(retry, self.device)["reason"], "invalid_receipt")
        self.assertEqual(self.device.calls, ["stage", "qualify"])

    def test_recovery_fails_closed_before_using_a_changed_backup(self):
        self.device.fault = "playing"
        trial.execute(self.args, self.device)
        self.device.phase = "paused"
        (self.work / "original-ui").write_bytes(b"unexpected")
        result = trial.execute(trial.parse(["restore", str(self.work)]), self.device)
        self.assertFalse(result["success"])
        self.assertNotIn("restore", self.device.calls)

    def interrupted(self):
        self.device.fault = "lost_return"
        failed = trial.execute(self.args, self.device)
        self.assertFalse(failed["restored"])
        self.device = Device()
        self.device.live["boot"] = "a" * 64
        return trial.parse(["inspect", str(self.work)])

    def test_observe_reboot_without_adopting_it_for_recovery(self):
        args = self.interrupted()
        receipt = (self.work / "receipt.json").read_bytes()
        with patch.object(self.device, "reconcile", side_effect=AssertionError), \
                patch.object(self.device, "release_ui", side_effect=AssertionError):
            result = trial.execute(args, self.device)
        self.assertTrue(result["success"], result)
        self.assertFalse(result["same_boot"])
        self.assertFalse(result["restored"])
        self.assertEqual(result["event"], "disc_build_inspect_v1")
        self.assertEqual(result["installed"]["pcm_delta"], 0)
        for private in (INSTANCE, BASE["native"], self.device.live["boot"], json.loads(receipt)["label"]):
            self.assertNotIn(private, json.dumps(result))
        self.assertEqual((self.work / "receipt.json").read_bytes(), receipt)
        self.assertEqual((self.work / "original-ui").read_bytes(), OLD)
        retry = trial.execute(trial.parse(["restore", str(self.work)]), self.device)
        self.assertEqual(retry["reason"], "different_boot")
        self.assertFalse(retry["restored"])
        self.assertEqual(self.device.calls, [])

    def test_inspecting_a_failed_rebind_never_retries_the_switch(self):
        self.device.fault = "lost_return"
        trial.execute(self.args, self.device)
        before = list(self.device.calls)
        result = trial.execute(trial.parse(["inspect", str(self.work)]), self.device)
        self.assertTrue(result["same_boot"])
        self.assertFalse(result["success"])
        self.assertEqual(result["reason"], "trial_ui_binding")
        self.assertEqual(self.device.calls, before)
        self.assertEqual((self.work / "original-ui").read_bytes(), OLD)

    def test_inspection_checks_all_original_binaries_binding_and_playback(self):
        args = self.interrupted()
        for key, value in dict(native="c" * 64, helper="c" * 64, art="c" * 64,
                               ui="c" * 64, binding="ram", source="ram").items():
            with self.subTest(key=key), patch.dict(self.device.live, {key: value}):
                result = trial.execute(args, self.device)
                self.assertFalse(result["success"])
                self.assertNotIn("installed", result)
        self.device.phase = "playing"
        self.assertFalse(trial.execute(args, self.device)["success"])
        self.assertEqual(self.device.calls, [])

    def test_inspection_catches_a_second_change_during_the_idle_window(self):
        args = self.interrupted()
        initial = self.device.live
        initial["boot"] = json.loads((self.work / "receipt.json").read_bytes())["boot"]
        for change in [dict(boot="c" * 64), dict(ui="c" * 64), dict(binding="ram")]:
            with patch.object(self.device, "snapshot", side_effect=[initial, dict(initial, **change)]):
                result = trial.execute(args, self.device)
                self.assertFalse(result["success"])
                self.assertEqual(result["same_boot"], "boot" not in change)
                self.assertNotIn("installed", result)
        self.assertEqual(self.device.calls, [])

    def test_inspection_leaves_an_unrelated_directory_empty(self):
        self.work.mkdir(mode=0o700)
        result = trial.execute(trial.parse(["inspect", str(self.work)]), self.device)
        self.assertFalse(result["success"])
        self.assertEqual(list(self.work.iterdir()), [])

    def test_other_queue_or_duration_is_not_the_trial(self):
        pb = dict(phase="paused", generation=2, load_pending=False, control_pending=False, sink_running=False)
        q = dict(instance_id=INSTANCE, epoch=1, generation=2, kind="radio", current=ROW)
        ticket = trial.selection_ticket(INSTANCE, 120000, ROW)
        trial.require_quiet(pb, q, ticket)
        for delta in [dict(epoch=2), dict(instance_id="f" * 32), dict(kind="album"),
                      dict(generation=1), dict(current=dict(ROW, duration_ms=140000)),
                      dict(current=dict(ROW, title="Other")), dict(current=dict(ROW, artist="Other"))]:
            with self.subTest(delta=delta), self.assertRaises(trial.Refused):
                trial.require_quiet(pb, dict(q, **delta), ticket)

    def test_invalid_build_receipt_prevents_all_writes(self):
        (self.build / "native" / trial.BINARIES["native"]).write_bytes(b"other")
        result = trial.execute(self.args, self.device)
        self.assertFalse(result["success"])
        self.assertEqual(self.device.calls, [])

    def test_first_pcm_stages_keep_only_optional_bounded_integers(self):
        event = dict(event="disc_select_first_pcm_v1", select_ms=1315, metadata_ms=216,
                     resolve_ms=126, stream_ms=410, key_ms=141, load_first_pcm_ms=360)
        stages = dict(before_prepare_ms=6, stop_ms=1, scratch_ms=0, load_decoded_ms=359, pacer_ms=0)
        raw = [event, dict(event, **stages, label="PRIVATE", ignored=123)]
        for name, bad in zip(stages, [False, "PRIVATE", -1, 2 ** 32, 0.5]):
            raw.append(dict(event, **{name: bad}))
        self.assertEqual(trial.timings(b"\n".join(json.dumps(row).encode() for row in raw)),
                         [event, dict(event, **stages)] + [event] * len(stages))
        # Older native builds did not split storage resolution from opening the stream.
        del event["resolve_ms"]
        self.assertEqual(trial.timings(json.dumps(event).encode()), [event])
        self.assertEqual(trial.timings(json.dumps(dict(event, **stages)).encode()), [dict(event, **stages)])

    def test_packet_details_need_two_unambiguous_summaries_and_no_private_fields(self):
        start = dict(event="disc_managed_helper_report_v1", state=2, kind=0, start_phase=6,
                     start_error=0, start_elapsed_ms=25, start_completed_ms=[1, 5, 12, 17, 21])
        detail = dict(max_gap_packet=76, padded_stop_gap_us=0, over_100_ms=1,
                      keepalives=1, max_keepalive_us=132000, keepalive_error=0, max_after_keepalive_us=9000)
        base = dict(packets=402, max_gap_us=106000, over_30_ms=1)
        first = dict(event="disc_sender_timing_v1", state=4, sender=dict(base, **detail, name="PRIVATE"))
        last = dict(first, sender=dict(first["sender"], max_gap_packet=402, padded_stop_gap_us=106000))

        def collect(*events):
            return trial.timings(b"\n".join(json.dumps(e).encode() for e in events))

        a, b = collect(start, first, start, last)
        self.assertEqual(a["packet_detail"], detail)
        self.assertEqual(b["packet_detail"], dict(detail, max_gap_packet=402, padded_stop_gap_us=106000))
        self.assertNotIn("PRIVATE", json.dumps([a, b]))
        # The helper gained peak positions before it gained OPTIONS clocks.
        # A newer native service fills those absent fields with zeros.
        position = dict(max_gap_packet=76, padded_stop_gap_us=0, over_100_ms=1)
        old = dict(base, **position)
        defaults = dict(old, keepalives=0, max_keepalive_us=0, keepalive_error=0, max_after_keepalive_us=0)
        for legacy in (old, defaults):
            stop = dict(first, sender=legacy)
            pair = collect(start, stop, start, stop)
            self.assertEqual([e["packet_detail"] for e in pair], [position, position])
        for invalid in (base, dict(first["sender"], keepalives=False)):
            pair = collect(start, first, start, dict(last, sender=invalid))
            self.assertTrue(all("packet_detail" not in e and "receiver_ms" in e for e in pair))
        for change in (dict(max_gap_packet=0), dict(over_100_ms=-1), dict(padded_stop_gap_us=2**32),
                       dict(max_after_keepalive_us="PRIVATE"), dict(max_keepalive_us=0.5)):
            pair = collect(start, first, start, dict(last, sender=dict(last["sender"], **change)))
            self.assertTrue(all("packet_detail" not in e for e in pair))
        for events in ((first, last), (start, first, dict(event="disc_log_dropped_v1"), start, last),
                       (start, first, start, dict(last, state=3))):
            self.assertEqual(collect(*events), [dict(event=first["event"], **base)] * 2)

    def test_receiver_clocks_require_two_complete_start_stop_pairs(self):
        start = dict(event="disc_managed_helper_report_v1", state=2, kind=0, start_phase=6,
                     start_error=0, start_elapsed_ms=291, start_completed_ms=[2, 21, 102, 198, 290],
                     secret="PRIVATE")
        second = dict(start, start_elapsed_ms=322, start_completed_ms=[0, 0, 32, 296, 322])
        data = dict(packets=220, max_gap_us=24600, over_30_ms=0)
        stop = dict(event="disc_sender_timing_v1", state=4, sender=data)

        def collect(*items):
            return trial.timings(b"\n".join(json.dumps(row).encode() for row in items))

        plain = dict(event=stop["event"], **data)
        self.assertEqual(collect(start, stop, second, stop),
                         [dict(plain, receiver_ms=[2, 21, 102, 198, 290, 291]),
                          dict(plain, receiver_ms=[0, 0, 32, 296, 322, 322])])
        for change in (dict(start_error=1), dict(start_phase=4), dict(start_elapsed_ms=4001),
                       dict(start_elapsed_ms=200), dict(start_completed_ms=[2, 21, 9, 200, 290]),
                       dict(start_completed_ms=[False, 1, 2, 3, 4]), dict(start_completed_ms="PRIVATE")):
            self.assertEqual(collect(dict(start, **change), stop, second, stop), [plain, plain])
        for events in ((stop, second, stop), (start, second, stop, stop),
                       (start, stop, start, second, stop), (start, dict(stop, state=3), second, stop)):
            self.assertEqual(collect(*events), [plain, plain])

        # Exercise the device's actual filter locally. Real helper reports
        # repeat the startup trace at Stop and when returning to Listening.
        device = trial.Device("example.invalid", "dummy")
        label = "trial_" + "c" * 16
        private = self.root / label
        private.mkdir()
        log = private / "native.stderr"

        def local(script, arg):
            script = script.replace("/tmp/disc-dev/", "./")
            return subprocess.check_output(["sh", "-s", "--", arg], cwd=self.root, input=script.encode())

        def write(events):
            log.write_text("".join(json.dumps(row, separators=(",", ":")) + "\n" for row in events))

        with patch.object(device, "shell", local):
            write([start, dict(start, state=4), stop, dict(start, state=1), second, dict(second, state=4), stop])
            self.assertEqual(device.timings(label), collect(start, stop, second, stop))
            for marker in (dict(start, state=3), dict(start, state=5), dict(event="disc_log_dropped_v1", count=1),
                           dict(event="disc_sender_fault_v1", state=5), dict(start, start_error=1)):
                with self.subTest(marker=marker["event"], state=marker.get("state")):
                    write([start, marker, stop, second, stop])
                    self.assertEqual(device.timings(label), [plain, plain])
            for broken in (start, stop):
                write([start, stop, second, stop])
                with log.open("a") as out:
                    out.write(json.dumps(broken, separators=(",", ":"))[:-2] + "\n")
                with self.subTest(broken=broken["event"]):
                    self.assertEqual(device.timings(label), [plain, plain])
            write([dict(event="disc_audio_wait_v1", wait_us=5000)] * 20 + [start, stop, second, stop])
            bounded = device.timings(label)
            self.assertEqual(len(bounded), 16)
            self.assertNotIn("receiver_ms", str(bounded))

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
        for mode in ("boot", "foreign", "playing", "later", "refused", "space"):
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
        for mode in ("paused", "resume_refused", "binding", "after_stage"):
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

    def test_retry_after_lost_return_allocates_a_fresh_ui_stage(self):
        self.device.fault = "lost_return"
        first = trial.execute(self.args, self.device)
        self.assertEqual(first["restore_error"], "lost_return")
        self.assertEqual(first["restore_step"], "restore_ui")
        self.assertFalse(first["restored"])
        self.device.fault = None
        result = trial.execute(trial.parse(["restore", str(self.work)]), self.device)
        self.assertTrue(result["success"], result)
        self.assertEqual(len(set(self.device.stages)), 3)
        self.assertEqual(self.device.calls.count("qualify"), 1)

    def test_diagnose_return_refusal_before_and_after_stage_cleanup(self):
        for operation, step in [("snapshot", "verify_ui"), ("cleanup", "release_native"),
                                ("observe", "verify_idle"), ("release_ui", "release_ui")]:
            with self.subTest(step=step):
                self.args.directory = self.root / operation
                device = Device()
                original = getattr(device, operation)

                def refused_on_return(*args, **kwargs):
                    if "bind-base" in device.calls:
                        raise trial.Refused("device_refused")
                    return original(*args, **kwargs)

                with patch.object(device, operation, refused_on_return):
                    result = trial.execute(self.args, device)
                self.assertEqual(result["restore_error"], "device_refused")
                self.assertEqual(result["restore_step"], step)
                self.assertTrue(result["playback"]["stopped"])
                self.assertFalse(result["success"] or result["restored"])
                self.assertTrue((self.args.directory / "original-ui").is_file())
                retry = trial.parse(["restore", str(self.args.directory)])
                self.assertTrue(trial.execute(retry, device)["success"])
                self.assertEqual(device.calls.count("qualify"), 1)

    def test_inspection_failure_reports_only_a_fixed_reason(self):
        device = trial.Device("test", "fixture")
        for code, expected in [(4, "missing_process"), (5, "unexpected_owner"),
                               (7, "unexpected_ui_binding"), (255, "ssh_failed"),
                               (127, "device_refused")]:
            response = subprocess.CompletedProcess([], code, stdout=b"PRIVATE", stderr=b"PRIVATE")
            with self.subTest(code=code), patch.object(trial.subprocess, "run", return_value=response), \
                    self.assertRaisesRegex(trial.Refused, "^" + expected + "$"):
                device.snapshot("trial_" + "1" * 16)

    def test_failed_backup_cleanup_cannot_pass(self):
        unlink = Path.unlink

        def block_backup(path, *args, **kwargs):
            if path.name == "original-ui":
                raise OSError("simulated failure")
            return unlink(path, *args, **kwargs)

        with patch.object(Path, "unlink", block_backup):
            result = trial.execute(self.args, self.device)
        self.assertFalse(result["success"])
        self.assertFalse(result["restored"])
        self.assertEqual(result["restore_error"], "operation_failed")
        self.assertEqual(result["restore_step"], "release_backup")

    def test_return_and_rollback_need_space_too(self):
        device = trial.Device("root@fixture", "none")
        with patch.object(device, "shell", return_value=b"14000\n"), self.assertRaises(trial.Refused):
            device.check_space(4201520, 4201520)
        with patch.object(device, "shell", return_value=b"50000\n"):
            device.check_space(4201520, 4201520)


class StartupCheck(unittest.TestCase):
    def settle(self, *states):
        now = [0]
        reads = iter(states)
        self.commands = []

        def probe(*_, args, **kwargs):
            command = json.loads(args[0])["command"]
            self.commands.append(command)
            if command == "status":
                now[0], phase, playback = next(reads)
                live = phase == "signed_in"
                data = dict(state=dict(phase=phase, busy=not live, grant_present=live,
                                       load_queued=False, playback=dict(
                                           phase=playback, generation=int(playback != "idle"),
                                           load_pending=False, control_pending=False,
                                           sink_running=playback == "playing")))
            else:
                self.assertEqual(command, "queue_status")
                data = dict(queue=dict(kind="none", pending=False))
            return json.dumps(dict(ok=True, accepted=False, error=None, **data)).encode()

        with patch.object(trial.player, "run_probe", probe), \
                patch.object(trial.time, "monotonic", lambda: now[0]), \
                patch.object(trial.time, "sleep"):
            trial.Device("test", "fixture").quiet(None)

    def test_empty_startup_can_finish_a_slow_session_recovery(self):
        self.settle((1, "restoring", "idle"), (39, "recovering", "idle"),
                    (71, "recovering", "idle"), (82, "signed_in", "idle"))
        self.assertEqual(self.commands, ["status"] * 4 + ["queue_status"])

    def test_wait_is_bounded_and_never_waits_out_playback(self):
        for phase, playback, seconds in (("recovering", "idle", 121), ("searching", "idle", 36),
                                         ("recovering", "paused", 36)):
            with self.subTest(phase=phase, playback=playback), \
                    self.assertRaisesRegex(trial.Refused, "service_not_ready"):
                self.settle((seconds, phase, playback))
        with self.assertRaisesRegex(trial.Refused, "unowned_playback"):
            self.settle((1, "recovering", "idle"), (2, "recovering", "playing"))
        self.assertEqual(self.commands, ["status", "status"])


class TrialShell(unittest.TestCase):
    label = "trial_1111111111111111"
    pin = digest(b"fixture")

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = self.root = Path(temp.name).resolve()
        self.run = root / "run/disc-spotify"
        self.stage = root / "tmp/disc-dev" / self.label
        self.lock = self.stage.parent / ".upload"
        self.base = root / "opt/diskos/bin"
        self.proc = root / "proc"
        for d in (self.run, self.stage, self.base, root / "etc/init.d", self.proc / "sys/kernel/random",
                  root / "usr/data"):
            d.mkdir(parents=True)
        for name in ("disc-resident-service", "disc-audio", "diskos-artdec"):
            (self.base / name).write_bytes(b"fixture")
        (root / "tmp/disc-spotify-app").symlink_to(self.base)
        (root / "tmp/.diskos_ready").touch()
        (self.proc / "sys/kernel/random/boot_id").write_bytes(b"fixture")
        (self.stage / "trial").write_text(self.pin + "\n")
        (self.stage / "restore-init").touch()
        (self.run / "native.stop").touch()
        for script in (self.base / "diskos-selected", root / "etc/init.d/S99disc_spotify"):
            script.write_text('#!/bin/sh\n[ "$1" != start ] || touch started\n')
            script.chmod(0o700)

    def script(self, template, *args):
        # Rebase the device paths in a single pass. Leave /proc/self/fd/9
        # real so the kernel verifies the locked file descriptor.
        script = re.sub(r"/(?:tmp/|etc/init.d/|usr/data|opt/diskos/|run/disc-spotify|proc/(?!self/fd))",
                        lambda m: str(self.root) + m.group(0), template)
        return subprocess.run(["sh", "-s", "--", self.label, *args], input=script,
                              text=True, capture_output=True, cwd=self.root, timeout=4)

    def repair(self):
        return self.script(trial.RECONCILE, self.pin, self.pin, self.pin)

    def test_restart_requires_a_confirmed_missing_candidate_and_stopped_init(self):
        for blocked in ("run/disc-spotify/native.pid", "run/disc-spotify/native.owner",
                        "tmp/.disc_spotify_selection", "run/disc-spotify/control.lock"):
            with self.subTest(blocked=blocked):
                (self.root / blocked).touch()
                self.assertNotEqual(self.repair().returncode, 0)
                self.assertFalse((self.root / "started").exists())
                (self.root / blocked).unlink()
        self.assertEqual(self.repair().returncode, 0)
        self.assertTrue((self.root / "started").exists())

    def test_missing_or_different_marker_never_restarts_the_service(self):
        (self.stage / "trial").write_text("another boot")
        self.assertNotEqual(self.repair().returncode, 0)
        self.assertFalse((self.root / "started").exists())

    @unittest.skipUnless(shutil.which("flock") and Path("/proc/self/fd").is_dir(), "Linux trial lease")
    def test_only_an_abandoned_lock_for_this_trial_can_be_recovered(self):
        self.lock.write_text("other\n")
        self.assertNotEqual(self.repair().returncode, 0)
        self.assertEqual(self.lock.read_text(), "other\n")
        self.lock.write_text(str(self.stage) + "\n")
        with self.lock.open() as handle:
            fcntl.flock(handle, fcntl.LOCK_EX)
            self.assertNotEqual(self.repair().returncode, 0)
            self.assertTrue(self.lock.exists())
            self.assertFalse((self.root / "started").exists())
        self.assertEqual(self.repair().returncode, 0)
        self.assertFalse(self.lock.exists())
        self.assertTrue((self.root / "started").exists())

    def process(self, pid, parent, name, exe=None):
        folder = self.proc / str(pid)
        folder.mkdir()
        (folder / "comm").write_text(name + "\n")
        (folder / "stat").write_text(f"{pid} ({name}) S {parent} " + "0 " * 17 + "123\n")
        if exe is not None:
            (folder / "exe").symlink_to(exe)
        return folder

    def test_installed_snapshot_requires_the_supervisor_and_its_actual_child(self):
        (self.run / "native.stop").unlink()
        live = self.root / "usr/data/mq_ui"
        live.write_bytes(b"fixture")
        ui = self.process(400, 1, "mq_ui", live)
        alias = self.root / "tmp/disc-spotify-app"
        (ui / "environ").write_bytes((f"DISC_AUDIO_HELPER_PATH={alias}/disc-audio\0"
                                      f"DISC_SPOTIFY_ARTDEC_PATH={alias}/diskos-artdec\0").encode())
        self.process(410, 1, "S99disc_spotify")
        child = self.process(411, 410, "S99disc_spotify")
        native = self.base / "disc-resident-service"
        self.process(420, 411, "resident", native)
        helper = self.process(430, 420, "disc-audio", self.base / "disc-audio")
        (helper / "cmdline").write_bytes(b"disc-audio\0")
        (self.run / "native.pid").write_text("420\n")
        (self.run / "native.watch").write_text("410 123\n")
        (self.run / "native.owner").write_text(f"420 123 {native.stat().st_ino}\n")
        result = self.script(trial.INSPECT)
        self.assertEqual(result.returncode, 0, result)
        self.assertEqual(trial.parse_snapshot(result.stdout.encode())["source"], "base")
        stat = (helper / "stat").read_bytes()
        (helper / "stat").write_text("430 (disc-audio) S 1\n")
        self.assertEqual(self.script(trial.INSPECT).returncode, 6)
        (helper / "stat").write_bytes(stat)
        for name in ("native.owner", "native.watch"):
            record = self.run / name
            valid = record.read_bytes()
            record.unlink()
            self.assertEqual(self.script(trial.INSPECT).returncode, 5)
            for incomplete in (b"", valid.rstrip()):
                record.write_bytes(incomplete)
                self.assertEqual(self.script(trial.INSPECT).returncode, 5)
            record.write_bytes(valid)
        (self.run / "native.watch").write_text("410 999\n")
        self.assertNotEqual(self.script(trial.INSPECT).returncode, 0)
        (self.run / "native.watch").write_text("410 123\n")
        (child / "stat").write_text("411 (sh) S 1\n")
        self.assertNotEqual(self.script(trial.INSPECT).returncode, 0)

    def test_missing_helper_only_allows_retirement_of_a_verified_trial(self):
        live = self.root / "usr/data/mq_ui"
        live.write_bytes(b"fixture")
        ui = self.process(400, 1, "mq_ui", live)
        alias = self.root / "tmp/disc-spotify-app"
        (ui / "environ").write_bytes((f"DISC_AUDIO_HELPER_PATH={self.stage}/disc-audio\0"
                                      f"DISC_SPOTIFY_ARTDEC_PATH={alias}/diskos-artdec\0").encode())
        (self.stage / "disc-resident-service").write_bytes(b"fixture")
        (self.stage / "disc-audio").write_bytes(b"helper")
        (self.stage / "native.pid").write_text("420\n")
        self.process(420, 1, "resident", self.stage / "disc-resident-service")
        self.assertNotEqual(self.script(trial.INSPECT, "verify").returncode, 0)
        result = self.script(trial.INSPECT, "recover")
        self.assertEqual(result.returncode, 0, result)
        actual = trial.parse_snapshot(result.stdout.encode())
        self.assertEqual((actual["source"], actual["helper"]), ("ram", digest(b"helper")))
        foreign = self.process(430, 420, "disc-audio", self.base / "disc-audio")
        (foreign / "cmdline").write_bytes(b"disc-audio\0")
        self.assertNotEqual(self.script(trial.INSPECT, "recover").returncode, 0)

    def test_service_only_requires_the_actual_installed_helper_child_and_launch_path(self):
        live = self.root / "usr/data/mq_ui"
        live.write_bytes(b"fixture")
        ui = self.process(400, 1, "mq_ui", live)
        alias = self.root / "tmp/disc-spotify-app"
        (ui / "environ").write_bytes((f"DISC_AUDIO_HELPER_PATH={alias}/disc-audio\0"
                                      f"DISC_SPOTIFY_ARTDEC_PATH={alias}/diskos-artdec\0").encode())
        (self.stage / "disc-resident-service").write_bytes(b"fixture")
        (self.stage / "native.pid").write_text("420\n")
        service = self.process(420, 1, "resident", self.stage / "disc-resident-service")
        path = self.base / "disc-audio"
        (service / "cmdline").write_bytes(f"native\0--audio-helper\0{path}\0".encode())
        self.assertNotEqual(self.script(trial.INSPECT, "verify", "service").returncode, 0)
        self.assertEqual(self.script(trial.INSPECT, "recover", "service").returncode, 0)
        helper = self.process(430, 420, "disc-audio", path)
        (helper / "cmdline").write_bytes(b"disc-audio\0")
        result = self.script(trial.INSPECT, "verify", "service")
        self.assertEqual(result.returncode, 0, result)
        actual = trial.parse_snapshot(result.stdout.encode())
        self.assertEqual((actual["source"], actual["binding"], actual["helper"]), ("ram", "base", self.pin))
        self.assertNotEqual(self.script(trial.INSPECT, "verify").returncode, 0)
        (helper / "stat").write_text("430 (disc-audio) S 1\n")
        self.assertNotEqual(self.script(trial.INSPECT, "recover", "service").returncode, 0)
        (helper / "stat").write_text("430 (disc-audio) S 420\n")
        (service / "cmdline").write_bytes(f"native\0--other\0{path}\0".encode())
        self.assertNotEqual(self.script(trial.INSPECT, "verify", "service").returncode, 0)


class Retirement(unittest.TestCase):
    def test_release_never_unlinks_live_or_unrecognized_stages(self):
        label = "trial_0000000000000001"
        for mode in ("bound", "running", "changed", "other", "stopped"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                stage = root / "tmp/disc-dev" / label
                stage.mkdir(parents=True)
                (stage / "disc-audio").write_bytes(b"fixture")
                if mode != "other":
                    (stage / "trial").write_text(digest(b"other" if mode == "changed" else b"fixture"))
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
