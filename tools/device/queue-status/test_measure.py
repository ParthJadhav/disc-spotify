"""Synthetic DISC observations. No SSH, audio or account required."""
import contextlib
import io
import json
from pathlib import Path
import subprocess
import sys
import os
import signal
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_catalog_status import fixture, queued, wire
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import check_player as measure
import check_build as build


def resources(tick, boot="a" * 32):
    return (f"{boot} {tick * 200} 2 49000\n" +
            "".join(f"{role} {i} 10 {tick * 5} 2048\n"
                    for i, role in enumerate(("ui", "native", "audio", "player"), 100)) + "end\n").encode()


def observation(phase="playing", *, generation=3, queue=None):
    q = queued()
    q["queue"].update(generation=generation, shuffle=False, repeat="off", saved=None, skipped=0)
    if queue is not None:
        q["queue"].update(queue)
    if phase == "stopped":
        q["queue"]["auto_enabled"] = False
    if phase == "idle":
        q["queue"].update(epoch=0, generation=0, kind="none", current=None, can_next=False, auto_enabled=False)
    lines = [resources(10), wire(q)]
    for i in range(4):
        state = fixture()["state"]
        state.update(phase="ready", error=None)
        pcm = i * 88200 if phase == "playing" else 0
        state["playback"].update(phase=phase, pcm_samples=pcm, pcm_nonzero=pcm // 2,
                                 sink_running=phase == "playing", generation=0 if phase == "idle" else generation)
        lines.extend([f"{20 + i}.00\n".encode(), wire(dict(fixture(), state=state))])
    return b"".join([*lines, wire(q), resources(13)])


class PlayerWindow(unittest.TestCase):
    def test_profile_uses_validated_process_identities_privately(self):
        row = ("a" * 32, 5, 0, 1, 180000)
        ids = []
        report = measure.evaluate(observation("idle"), "idle", 3, watch=ids)
        self.assertEqual(ids, [100, 10, 101, 10, 102, 10, 103, 10])
        self.assertNotIn("100", json.dumps(report))
        cmd = measure.remote_command(b"probe", 3, "qualify", (*row, *ids))
        self.assertIn("--profile-row", cmd)
        self.assertNotIn("--profile-row", measure.remote_command(b"probe", 3, "qualify", row))

    def test_playing_profile_requires_both_windows_without_leaking_input(self):
        raw = b"qualified 900 3000 264600 121 8 350 3100 273420 80 8 2\n"
        usage = b"usage 100 31000 18 4000 60 13500 3 5020 0 6200 33500 0 4100 31 13400 2 5000 9 6000\n"
        report, generation, epoch = measure.qualification(raw + usage, 3, 7, profile=True)
        self.assertEqual((generation, epoch), (8, 2))
        self.assertEqual(report["start"]["cpu_percent_one_core"], dict(ui=6, native=20, audio=1, player=0))
        self.assertEqual(report["resume"]["cpu_percent_one_core"]["native"], 10)
        self.assertEqual(report["resume"]["rss_kib"]["player"], 6000)
        self.assertEqual(report["start"]["available_kib"], 31000)
        for extra in (b"", usage + b"PRIVATE", usage.replace(b"100 ", b"0 ", 1),
                      usage.replace(b"6200 ", b"0 "), usage.replace(b"3 5020", b"3 PRIVATE"),
                      usage.replace(b"31000", b"4294967296"), usage[:-10] + b"\n"):
            with self.assertRaisesRegex(measure.CheckFailed, "^invalid_profile$"):
                measure.qualification(raw + extra, 3, 7, profile=True)
        with self.assertRaises(measure.CheckFailed):
            measure.qualification(raw + usage, 3, 7)

    def test_trial_profile_uses_the_candidate_pids_and_verifies_stop(self):
        args = build.parse(["run", "/tmp/example", "--profile", "--search", "test", "--select-row", "2"])
        device = build.Device("test", "fixture", profile=args.profile)
        row = ("c" * 32, 8, 0, 1, 180000)
        with self.assertRaisesRegex(measure.CheckFailed, "^profile_unavailable$"):
            device.play(args, row)
        old = observation("idle").replace(b"ui 100 10", b"ui 501 50")
        receipt = (b"qualified 1350 3050 269010 142 12 390 3100 273420 71 1 3\n"
                   b"usage 100 31000 18 4000 60 13500 3 5020 0 6200 33500 0 4100 31 13400 2 5000 9 6000\n")
        stopped = observation("stopped", generation=1, queue=dict(instance_id=row[0], epoch=3, kind="radio"))
        with mock.patch.object(measure, "run_probe", side_effect=[old, observation("idle"), receipt, stopped]) as run:
            device.observe("idle")
            self.assertEqual(device.ui_identity, (501, 50))
            device.observe("idle")
            self.assertEqual(device.ui_identity, (100, 10))
            report = device.play(args, row)
        self.assertEqual(run.call_args_list[2].kwargs["args"], (*row, 100, 10, 101, 10, 102, 10, 103, 10))
        self.assertEqual(report["start"]["rss_kib"]["native"], 13500)
        self.assertEqual(report["post_stop"]["pcm_delta"], 0)
        self.assertNotIn(row[0], json.dumps(report))

    def test_helper_can_have_a_separate_dacp_publisher(self):
        raw = observation().replace(b"end\n", b"publisher 180 20 10 1024\nend\n")
        self.assertEqual(measure.evaluate(raw, "playing", 3)["rss_kib"]["publisher"], 1024)
        with self.assertRaises(ValueError):
            measure.evaluate(raw.replace(b"publisher 180", b"publisher 181", 1), "playing", 3)

    def test_healthy_window(self):
        for phase in ("playing", "paused", "idle", "stopped"):
            with self.subTest(phase=phase):
                stats = measure.evaluate(observation(phase), phase, 3)
                self.assertEqual(stats["samples"], 4)
                self.assertEqual(stats["pcm_delta"], 264600 if phase == "playing" else 0)
                self.assertEqual(stats["cpu_percent_one_core"]["ui"], 5.0)
                self.assertEqual(stats["rss_kib"]["native"], 2048)
                self.assertEqual(stats["available_kib"], 49000)
                self.assertNotIn("PRIVATE", json.dumps(stats))
                self.assertNotIn("instance_id", json.dumps(stats))

    def test_stopped_needs_a_disarmed_or_empty_queue(self):
        empty = observation("idle").replace(b'"phase": "idle"', b'"phase": "stopped"')
        self.assertEqual(measure.evaluate(empty, "stopped", 3)["pcm_delta"], 0)
        with self.assertRaises(ValueError):
            measure.evaluate(observation("stopped").replace(b'"auto_enabled": false', b'"auto_enabled": true'), "stopped", 3)

    def test_rejects_unhealthy_or_incomparable_samples(self):
        for old, new in [(b'"grant_present": true', b'"grant_present": false'),
                         (b'"phase": "ready"', b'"phase": "recovering"'),
                         (b'"failed": false', b'"failed": true'),
                         (b'"busy": false', b'"busy": true'),
                         (b'"control_pending": false', b'"control_pending": true'),
                         (b'"sink_running": true', b'"sink_running": false'),
                         (b'"generation": 3', b'"generation": 4'),
                         (b'"epoch": 2', b'"epoch": 3'),
                         (b'"shuffle": false', b'"shuffle": true'),
                         (b'"repeat": "off"', b'"repeat": "track"'),
                         (b'"saved": null', b'"saved": true'),
                         (b"0123456789abcdef", b"1123456789abcdef"),
                         (b'"pending": false', b'"pending": true'),
                         (b'"pcm_samples": 88200', b'"pcm_samples": 0'),
                         (b'"pcm_samples": 264600', b'"pcm_samples": 180000'),
                         (b"21.00\n", b"42.00\n"), (b"23.00\n", b"22.10\n"),
                         (b"native 101 10", b"native 101 12"), (b"ui 100", b"ui 109"),
                         (b"a" * 32, b"b" * 32), (b"player 103", b"audio 103")]:
            with self.subTest(old=old, new=new):
                raw = observation()
                self.assertIn(old, raw)
                with self.assertRaises(ValueError):
                    measure.evaluate(raw.replace(old, new, 1), "playing", 3)
        with self.assertRaises(ValueError):
            measure.evaluate(observation("paused"), "playing", 3)
        with self.assertRaises(ValueError):
            measure.evaluate(observation("paused").replace(b'"pcm_samples": 0', b'"pcm_samples": 100', 1), "paused", 3)
        with self.assertRaises(ValueError):
            measure.evaluate(observation().replace(b'"pcm_nonzero": 44100', b'"pcm_nonzero": 0').replace(
                b'"pcm_samples": 88200', b'"pcm_samples": 0'), "playing", 3)
        with self.assertRaises(ValueError):
            measure.evaluate(observation() + b"PRIVATE\n", "playing", 3)
        with self.assertRaises(ValueError):
            measure.evaluate(observation()[:-4], "playing", 3)

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux /proc/self/fd execution")
    def test_remote_stage_is_empty_before_probe_and_after_bad_input(self):
        with tempfile.TemporaryDirectory(prefix="probe checks ") as tmp:
            root = Path(tmp)
            payload = b'#!/bin/sh\nset -eu\ntest -z "$(ls -A .)"\nprintf "ran %s %s\\n" "$1" "$2"\n'
            # Only the test replaces the target's tmpfs check and directory.
            command = measure.remote_command(payload, 3, "cycle")
            command = command.replace('grep -q " /tmp tmpfs " /proc/mounts', ':')
            command = command.replace("/tmp/disc-check.", "./disc-check.")
            for data in (payload, payload[:-4]):
                with self.subTest(valid=data == payload):
                    run = subprocess.run(["sh", "-c", command], input=data, cwd=root,
                                         capture_output=True, timeout=3)
                    self.assertEqual(run.returncode == 0, data == payload, run.stderr)
                    self.assertEqual(run.stdout, b"ran --resume-paused 3\n" if data == payload else b"")
                    self.assertEqual(list(root.iterdir()), [])

    def test_termination_does_not_need_another_ssh_connection(self):
        calls = []

        def run(argv, **options):
            calls.append(argv[-1])
            if "mktemp" in argv[-1]:
                self.assertTrue(callable(signal.getsignal(signal.SIGTERM)))
                signal.raise_signal(signal.SIGTERM)
            return subprocess.CompletedProcess(argv, 0, b"/tmp/disc-check.abc123", b"")

        with mock.patch.object(subprocess, "run", side_effect=run), \
                mock.patch.object(Path, "read_bytes", return_value=b"probe"), \
                self.assertRaisesRegex(measure.CheckFailed, "interrupted"):
            measure.observe("root@device", "/private/tmp/ctl", "playing", 3)
        self.assertEqual(len(calls), 2)
        self.assertIn("rmdir", calls[-1])
        self.assertIn("/proc/self/fd/", calls[-1])

    def test_cycle_needs_explicit_opt_in_and_a_short_window(self):
        for args in (["advance", "3"], ["advance", "11", "--resume-paused"],
                     ["start", "3"], ["start", "3", "--search", "test"],
                     ["start", "3", "--select-row", "1"],
                     ["start", "11", "--search", "test", "--select-row", "1"],
                     ["start", "3", "--search", "test", "--select-row", "0"],
                     ["paused", "3", "--search", "test", "--select-row", "1"],
                     ["cycle", "3"], ["cycle", "61", "--resume-paused"],
                     ["paused", "5", "--resume-paused"], ["cycle", "3", "--resume"]):
            with self.subTest(args=args), mock.patch("sys.argv", ["measure", *args]), \
                    mock.patch.object(subprocess, "run") as run, contextlib.redirect_stderr(io.StringIO()), \
                    self.assertRaises(SystemExit):
                measure.main()
            run.assert_not_called()

    def test_start_resolves_a_search_row_and_leaves_selection_to_the_guard(self):
        identity = "c" * 32
        for case in ("ok", "short", "stale", "changed", "unknown", "missing", "paused", "mismatch"):
            commands = []

            def remote(host, control, seconds, *, mode, args):
                if mode == "start":
                    commands.append(mode)
                    self.assertEqual(args, (identity, 8, 9, 1, 180000))
                    return b"ok 3050 269010\n"
                self.assertEqual(mode, "catalog")
                req = json.loads(args[0])
                cmd = req["command"]
                commands.append(cmd)
                response = dict(ok=True, error=None, accepted=False)
                if cmd == "info":
                    response["info"] = dict(instance_id=identity)
                elif cmd == "status":
                    search = "search_categories" in commands
                    tracks = "library_open" in commands
                    state = dict(phase="ready", busy=False, grant_present=True, error=None,
                                 load_queued=False, offset=0, generation=6 + search + tracks,
                                 authorization=dict(phase="complete"),
                                 playback=dict(phase="paused" if case == "paused" else "idle", generation=9,
                                               control_pending=False, load_pending=False, failed=False,
                                               sink_running=False))
                    if search:
                        state["library"] = dict(view="tracks" if tracks else "search", scanning=False,
                                                title="other" if case == "mismatch" else "test",
                                                entries=[] if tracks else [dict(kind="tracks")])
                    if tracks:
                        state["tracks"] = [dict(title="PRIVATE")] * 2
                        if case == "changed":
                            state["generation"] += 1
                    response["state"] = state
                elif cmd in ("library_open", "search_categories"):
                    self.assertEqual(req["instance_id"], identity)
                    self.assertEqual(req["generation"], 6 if cmd == "search_categories" else 7)
                    response["accepted"] = True
                elif cmd == "track_durations":
                    self.assertEqual(req["generation"], 8)
                    duration = 21000 if case == "short" else None if case == "unknown" else 180000
                    rows = [dict(index=0, duration_ms=180000), dict(index=1, duration_ms=duration)]
                    response["track_durations"] = dict(schema_version=1, generation=7 if case == "stale" else 8,
                                                       offset=0, rows=[] if case == "missing" else rows)
                else:
                    self.fail(cmd)
                return json.dumps(response).encode()

            out = io.StringIO()
            with self.subTest(case=case), mock.patch("sys.argv", [
                    "measure", "start", "3", "--search", "test", "--select-row", "2"]), \
                    mock.patch.dict(os.environ, DISC_HOST="root@test", DISC_CONTROL="/socket"), \
                    mock.patch.object(measure, "run_probe", side_effect=remote), \
                    mock.patch("time.sleep"), contextlib.redirect_stdout(out):
                self.assertEqual(measure.main(), int(case != "ok"))
                self.assertEqual("start" in commands, case == "ok")
                self.assertNotIn("PRIVATE", out.getvalue())
                self.assertNotIn(identity, out.getvalue())
                if case == "ok":
                    self.assertEqual(json.loads(out.getvalue()), dict(event="disc_player_start_v1",
                                     expect="start", success=True, seconds=3.05, pcm_delta=269010, paused=True))

    def test_qualify_uses_one_control_process_and_checks_stopped_resources(self):
        identity = "c" * 32
        args = (identity, 8, 9, 1, 180000)
        receipt = b"qualified 1350 3050 269010 142 12 390 3100 273420 71 10 3\n"
        for case, raw in [
            ("ok", receipt),
            ("bad_first", receipt.replace(b"269010", b"100")),
            ("bad_second", receipt.replace(b"3100", b"1999")),
            ("bad_seek", receipt.replace(b" 12 ", b" 251 ")),
            ("late_stop", receipt.replace(b" 71 ", b" 5001 ")),
            ("bad_generation", receipt.replace(b" 10 3\n", b" 40 3\n")),
            ("bad_epoch", receipt.replace(b" 10 3\n", b" 10 0\n")),
            ("extra", receipt + b"PRIVATE\n"),
            ("wrong_end", receipt),
            ("changed_instance", receipt),
            ("changed_generation", receipt),
            ("changed_epoch", receipt),
            ("wrong_kind", receipt),
            ("empty", receipt),
        ]:
            queue = dict(instance_id="a" * 32 if case == "changed_instance" else identity,
                         epoch=4 if case == "changed_epoch" else 3,
                         kind="playlist" if case == "wrong_kind" else "radio")
            if case == "empty":
                queue.update(epoch=0, generation=0, kind="none", current=None, can_next=False)
            responses = [raw, observation("paused" if case == "wrong_end" else "stopped",
                                         generation=11 if case == "changed_generation" else 10, queue=queue)]
            out = io.StringIO()
            with self.subTest(case=case), mock.patch("sys.argv", [
                    "measure", "qualify", "3", "--search", "test", "--select-row", "2"]), \
                    mock.patch.dict(os.environ, DISC_HOST="root@test", DISC_CONTROL="/socket"), \
                    mock.patch.object(measure, "search_row", return_value=args) as resolve, \
                    mock.patch.object(measure, "run_probe", side_effect=responses) as run, \
                    contextlib.redirect_stdout(out):
                self.assertEqual(measure.main(), int(case != "ok"))
                resolve.assert_called_once_with("root@test", "/socket", "test", 1, 16)
                self.assertEqual(run.call_args_list[0], mock.call("root@test", "/socket", 3, mode="qualify", args=args))
                self.assertNotIn("PRIVATE", out.getvalue())
                self.assertNotIn(identity, out.getvalue())
                data = json.loads(out.getvalue())
                self.assertEqual(data["event"], "disc_player_qualify_v1")
                self.assertEqual(data["success"], case == "ok")
                if case == "ok":
                    self.assertEqual(data["start"], dict(ready_ms=1350, seconds=3.05, pcm_delta=269010))
                    self.assertEqual((data["seek_ms"], data["seek_error_ms"]), (142, 12))
                    self.assertEqual(data["resume"], dict(ready_ms=390, seconds=3.1, pcm_delta=273420))
                    self.assertEqual(data["stop_ms"], 71)
                    self.assertTrue(data["stopped"])
                    self.assertEqual(data["post_stop"]["pcm_delta"], 0)
                elif raw != receipt:
                    self.assertEqual(data["reason"], "invalid_qualify")
                    self.assertEqual(run.call_count, 1)
                elif case != "wrong_end":
                    self.assertEqual(data["reason"], "selection_changed")
        command = measure.remote_command(b"probe", 3, "qualify", args)
        self.assertIn('--qualify-row "$2" "$3" "$4" "$5" "$6" "$7"', command)

    def test_advance_uses_a_distinct_guard_and_reports_successor_progress(self):
        out = io.StringIO()
        responses = [subprocess.CompletedProcess([], 0, raw, b"PRIVATE")
                     for raw in (b"", b"ok 3050 269010\n")]
        with mock.patch("sys.argv", ["measure", "advance", "3", "--resume-paused"]), \
                mock.patch.dict(os.environ, DISC_HOST="root@device", DISC_CONTROL="/private/tmp/ctl"), \
                mock.patch.object(Path, "read_bytes", return_value=b"probe"), contextlib.redirect_stdout(out), \
                mock.patch("subprocess.run", side_effect=responses) as run:
            self.assertEqual(measure.main(), 0)
            self.assertIn("--advance-paused", run.call_args.args[0][-1])
            self.assertGreaterEqual(run.call_args.kwargs["timeout"], 300)
            self.assertEqual(json.loads(out.getvalue()), dict(event="disc_player_advance_v1",
                             expect="advance", success=True, seconds=3.05, pcm_delta=269010, paused=True))

    def test_cycle_requires_exit_status_and_sanitized_progress(self):
        for code, raw, reason in ((0, b"ok 3050 269010\n", None),
                                  (0, b"ok 1 0\n", "invalid_cycle"),
                                  (0, b"ok 3050 269010\nPRIVATE\n", "invalid_cycle"),
                                  (1, b"paused\n", "failed_paused"),
                                  (1, b"refused\n", "refused"),
                                  (1, b"unconfirmed\n", "pause_unconfirmed"),
                                  (1, b"ok 3050 269010\n", "remote_failure")):
            def ok(data=b""):
                return subprocess.CompletedProcess([], 0, data, b"PRIVATE")

            responses = [ok(), subprocess.CompletedProcess([], code, raw, b"PRIVATE")]
            out = io.StringIO()
            with self.subTest(reason=reason), mock.patch("sys.argv", ["measure", "cycle", "3", "--resume-paused"]), \
                    mock.patch.dict(os.environ, DISC_HOST="root@device", DISC_CONTROL="/private/tmp/ctl"), \
                    mock.patch.object(Path, "read_bytes", return_value=b"probe"), contextlib.redirect_stdout(out), \
                    mock.patch.object(subprocess, "run", side_effect=responses) as run:
                self.assertEqual(measure.main(), int(reason is not None))
                self.assertIn("--resume-paused", run.call_args.args[0][-1])
                self.assertNotIn("PRIVATE", run.call_args.args[0][-1])
                self.assertEqual(run.call_count, 2)
                self.assertEqual(json.loads(out.getvalue()).get("reason"), reason)
                self.assertNotIn("PRIVATE", out.getvalue())

    def test_bounded_ssh_and_cleanup_without_private_output(self):
        def ok(raw=b""):
            return subprocess.CompletedProcess([], 0, raw, b"PRIVATE")

        for fail in (None, 0, 1, "malformed", "exit"):
            responses = [ok(), ok(observation())]
            if isinstance(fail, int):
                responses[fail] = subprocess.TimeoutExpired(["PRIVATE"], 5, output=b"PRIVATE")
            if fail == "malformed":
                responses[1] = ok(b"PRIVATE\n")
            if fail == "exit":
                responses[1] = subprocess.CompletedProcess([], 1, observation(), b"PRIVATE")
            out = io.StringIO()
            with self.subTest(fail=fail), mock.patch("sys.argv", ["measure", "playing", "3"]), \
                    mock.patch.dict(os.environ, DISC_HOST="root@device", DISC_CONTROL="/private/tmp/ctl"), \
                    mock.patch.object(Path, "read_bytes", return_value=b"probe"), contextlib.redirect_stdout(out), \
                    mock.patch.object(subprocess, "run", side_effect=responses) as run:
                self.assertEqual(measure.main(), int(fail is not None))
                for call in run.call_args_list:
                    self.assertIn("ProxyCommand=false", call.args[0])
                    self.assertLessEqual(call.kwargs["timeout"], 18)
                    self.assertTrue(call.kwargs["capture_output"])
                if fail != 0:
                    command = run.call_args.args[0][-1]
                    self.assertIn("sha256sum", command)
                    self.assertIn("trap", command)
                    self.assertIn("rmdir", command)
                    self.assertIn("/proc/self/fd/", command)
                    self.assertNotIn("--resume-paused", command)
                    self.assertEqual(run.call_args.kwargs["input"], b"probe")
                self.assertEqual(json.loads(out.getvalue())["success"], fail is None)
                self.assertNotIn("PRIVATE", out.getvalue())


if __name__ == "__main__":
    unittest.main()
