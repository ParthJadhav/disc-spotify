"""Offline checks for the MIPS service poll comparison."""
from pathlib import Path
import json
import runpy
import unittest

modes = runpy.run_path(str(Path(__file__).resolve().parents[1] / "test-native-modes.py"))


class ServicePolls(unittest.TestCase):
    def test_comparison_keeps_the_two_commands_and_per_run_percentiles_separate(self):
        pair = modes["compare_polls"]
        calls = []
        def fake(binary):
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
            ("status", dict(state=dict(phase="signed_out", grant_present=False, playback=dict(phase="idle")))),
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
