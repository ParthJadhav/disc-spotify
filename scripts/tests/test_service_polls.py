"""Offline checks for the MIPS service poll comparison."""
from pathlib import Path
import json
import os
import runpy
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parents[1]
modes = runpy.run_path(str(SCRIPTS / "test-native-modes.py"))


class ServicePolls(unittest.TestCase):
    def test_comparison_keeps_the_two_commands_and_per_run_percentiles_separate(self):
        pair = modes["compare_polls"]
        calls = []

        def fake(binary, reference):
            calls.append(binary)
            # The first baseline is slow. The comparison should keep the
            # outlier visible without letting it dominate the median.
            start = 200 if binary == "new" else 9000 if len(calls) == 1 else 300
            return {"status": (start, start + 10), "queue_status": (700, 1010)}
        report = pair("old", "new", run=fake)
        self.assertEqual(calls, ["old", "new", "new", "old"] * 4)
        self.assertEqual(report["status"]["before"]["median_us"], 300)
        self.assertEqual(report["status"]["before"]["max_run_median_us"], 9000)
        self.assertEqual(report["status"]["after"]["p95_us"], 210)
        self.assertEqual(report["status"]["median_delta_us"], -100)
        self.assertEqual(report["status"]["faster_runs"], 8)
        self.assertEqual(report["queue_status"]["median_delta_us"], 0)
        self.assertEqual(report["queue_status"]["faster_runs"], 0)

    def test_polls_must_come_from_this_idle_service(self):
        verify = modes["check_poll"]
        for name, reply in (
            ("status", dict(state=dict(phase="signed_out", generation=2**52, grant_present=False, playback=dict(phase="idle")))),
            ("queue_status", dict(queue=dict(instance_id="fixture", kind="none", current=None, generation=0))),
        ):
            valid = dict(reply, v=8, accepted=False, ok=True, error=None)
            verify(name, json.dumps(valid).encode() + b"\n", "fixture")
            for change in (dict(ok=False), dict(accepted=True), dict(v=7), dict(error="failure")):
                with self.assertRaises(AssertionError):
                    verify(name, json.dumps(dict(valid, **change)).encode() + b"\n", "fixture")
            if name == "queue_status":
                with self.assertRaises(AssertionError):
                    verify(name, json.dumps(valid).encode() + b"\n", "other")
                valid["queue"]["current"] = {"title": "unexpected"}
            else:
                valid["state"]["grant_present"] = True
            with self.assertRaises(AssertionError):
                verify(name, json.dumps(valid).encode() + b"\n", "fixture")

    def test_catalog_epoch_can_vary_only_between_services(self):
        state = dict(phase="signed_out", grant_present=False, playback=dict(phase="idle"))

        def status(epoch, **details):
            reply = dict(v=8, accepted=False, ok=True, error=None, state=dict(state, generation=epoch, **details))
            return modes["check_poll"]("status", json.dumps(reply).encode() + b"\n", "fixture")

        self.assertEqual(status(2**52), status(2**53 - 1))
        self.assertNotEqual(status(2**52), status(2**52, error="wrong"))
        self.assertNotEqual(status(2**52, busy=False), status(2**52, busy=0))
        for epoch in (0, 2**53, float(2**52)):
            with self.assertRaises(AssertionError):
                status(epoch)

    def test_wrong_wire_types_cannot_look_like_an_empty_queue(self):
        queue = dict(instance_id="test", kind="none", current=None, generation=0)
        valid = dict(v=8, ok=True, accepted=False, error=None, queue=queue)
        for response in (dict(valid, queue=dict(queue, generation=False)),
                         dict(valid, queue=dict(queue, generation=0.0)), dict(valid, v=8.0)):
            with self.subTest(response=response), self.assertRaises(AssertionError):
                modes["check_poll"]("queue_status", json.dumps(response).encode() + b"\n", "test")

    def test_comparison_mounts_only_the_binaries_and_driver_read_only(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            docker = root / "docker"
            docker.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
            docker.chmod(0o700)
            before, after = root / "old service", root / "new service"
            for folder in (before, after):
                folder.mkdir()
                binary = folder / "disc-resident-service"
                binary.touch(mode=0o700)

            def invoke(*args):
                return subprocess.run(["bash", SCRIPTS / "test-native-pressure.sh", *args],
                                      env=dict(os.environ, PATH=f"{root}:{os.environ['PATH']}"),
                                      text=True, capture_output=True)

            for compare in (False, True):
                result = invoke("--compare", before, after) if compare else invoke(after)
                self.assertEqual(result.returncode, 0, result.stderr)
                args = result.stdout.splitlines()
                for key, value in (("--network", "none"), ("--memory", "128m"),
                                   ("--memory-swap", "128m"), ("--cpus", "1")):
                    self.assertEqual(args[args.index(key) + 1], value)
                mounts = [args[i + 1] for i, arg in enumerate(args) if arg == "-v"]
                expected = [f"{SCRIPTS}/test-native-modes.py:/modes.py:ro",
                            f"{after}/disc-resident-service:/service:ro"]
                if compare:
                    expected.append(f"{before}/disc-resident-service:/baseline:ro")
                self.assertCountEqual(mounts, expected)
                mode = ["--compare", "/baseline"] if compare else ["--pressure"]
                self.assertEqual(args[args.index("/modes.py") + 1:],
                                 mode + ["qemu-mipsel", "-cpu", "P5600", "/service"])
            for args in (("--compare",), ("--compare", root, after), (before, after)):
                result = invoke(*args)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(result.stdout)
