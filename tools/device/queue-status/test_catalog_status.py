"""Host parser/privacy tests; never opens SSH or a device socket."""
import importlib.util
import hashlib
import json
import contextlib
import io
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock


spec = importlib.util.spec_from_file_location("catalog_status", Path(__file__).with_name("catalog_status.py"))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def fixture():
    return {"v": 7, "ok": True, "accepted": False, "error": None, "state": {
        "busy": False, "grant_present": True, "load_queued": False,
        "authorization": {"phone_url": "PRIVATE_PAIR_INFORMATION"},
        "tracks": [{"title": "PRIVATE_ACCOUNT_TEXT"}], "query": "PRIVATE_QUERY",
        "playback": {"phase": "playing", "generation": 3, "pcm_samples": 88200,
                     "pcm_nonzero": 88000, "sink_running": True, "failed": False,
                     "control_pending": False, "load_pending": False, "join_complete": False}}}


def wire(value):
    return (json.dumps(value) + "\n").encode()


class StatusProjection(unittest.TestCase):
    def test_only_public_projection_is_retained(self):
        safe = module.project(wire(fixture()))
        self.assertEqual(set(safe), {"playback", "state"})
        self.assertEqual(set(safe["playback"]), {"phase", *module.NUMBERS, *module.BOOLEANS})
        self.assertEqual(safe["playback"]["pcm_samples"], 88200)
        self.assertNotIn("PRIVATE", json.dumps(safe))

    def test_invalid_counter_types_and_relationship_refused(self):
        for value in (True, -1, 2**64, 1.5, "PRIVATE"):
            item = fixture(); item["state"]["playback"]["pcm_samples"] = value
            with self.subTest(value=value), self.assertRaises(ValueError):
                module.project(wire(item))
        item = fixture(); item["state"]["playback"]["pcm_nonzero"] = 88201
        with self.assertRaises(ValueError):
            module.project(wire(item))

    def test_fixed_phases_and_boolean_types(self):
        for phase in ("paused", "stopped", "ended"):
            item = fixture(); item["state"]["playback"]["phase"] = phase
            self.assertEqual(module.project(wire(item))["playback"]["phase"], phase)
        for field, value in (("phase", "PRIVATE_ERROR"), ("sink_running", 1)):
            item = fixture(); item["state"]["playback"][field] = value
            with self.assertRaises(ValueError):
                module.project(wire(item))

    def test_frame_and_duplicate_fields_refused(self):
        raw = wire(fixture())
        self.assertEqual(module.project(raw.rjust(32768)), module.project(raw))
        for value in (raw[:-1], raw + b"\n", raw.rjust(32769),
                      raw.replace(b'"v": 7', b'"v": 7, "v": 7')):
            with self.assertRaises(ValueError):
                module.project(value)

    def test_remote_failure_is_not_a_successful_observation(self):
        item = fixture(); item["ok"] = False; item["error"] = "PRIVATE_ERROR"
        with self.assertRaises(ValueError):
            module.project(wire(item))


def completed():
    item = fixture()
    item["completion"] = {"schema_version": 1, "generation": 4, "reason": "decoder_exhausted",
        "terminal_observed": True, "decoder_integrity_verified": False,
        "sink_stop_ack": True, "helper_stop_ack": True, "failed": False,
        "pcm_samples": 88200, "pcm_nonzero": 88000, "unused": "PRIVATE_TEXT"}
    return item


class CompletionProjection(unittest.TestCase):
    def test_only_terminal_public_fields_retained(self):
        safe = module.project(wire(completed()), completion=True)
        self.assertEqual(set(safe), {"completion"})
        self.assertEqual(set(safe["completion"]), {"schema_version", "reason", *module.NUMBERS, *module.COMPLETION_BOOLEANS})
        self.assertEqual(safe["completion"]["reason"], "decoder_exhausted")
        self.assertNotIn("PRIVATE", json.dumps(safe))

    def test_false_decoder_integrity_cannot_be_promoted(self):
        for field, value in (("decoder_integrity_verified", True), ("reason", "PRIVATE_ERROR"),
                             ("schema_version", True), ("helper_stop_ack", 1), ("pcm_samples", -1)):
            item = completed(); item["completion"][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                module.project(wire(item), completion=True)

    def test_nonterminal_completion_remains_nonterminal(self):
        item = completed(); item["completion"].update(reason="none", terminal_observed=False,
            sink_stop_ack=False, helper_stop_ack=False, pcm_samples=0, pcm_nonzero=0)
        self.assertFalse(module.project(wire(item), completion=True)["completion"]["terminal_observed"])

    def test_response_mode_cannot_be_confused(self):
        with self.assertRaises(ValueError):
            module.project(wire(fixture()), completion=True)
        item = completed(); del item["state"]
        with self.assertRaises(ValueError):
            module.project(wire(item))


def queued():
    return {"v": 7, "ok": True, "accepted": False, "error": None, "queue": {
        "schema": 1, "enabled": True, "instance_id": "0123456789abcdef" * 2,
        "epoch": 2, "kind": "playlist", "generation": 5, "pending": False,
        "auto_enabled": True, "can_next": True, "can_previous": False, "error": None,
        "current": {"title": "PRIVATE_TITLE spotify:track:PRIVATE_URI",
                    "artist": "PRIVATE_ARTIST", "duration_ms": 222000}}}


class QueueProjection(unittest.TestCase):
    def reject(self, item):
        with self.assertRaises(ValueError):
            module.project(wire(item), queue_status=True)

    def test_current_queue_settings_are_validated_and_discarded(self):
        # Current native includes the v8 fields even in replies to v7 peers.
        item = queued()
        expected = module.project(wire(item), queue_status=True)
        item["queue"].update(saved=True, shuffle=True, repeat="track")
        self.assertEqual(module.project(wire(item), queue_status=True), expected)
        item["queue"].update(skipped=2, saved=None, repeat="context")
        self.assertEqual(module.project(wire(item), queue_status=True), expected)
        for key, value in (("saved", 1), ("shuffle", None), ("repeat", "PRIVATE"),
                           ("repeat", []), ("skipped", True), ("skipped", -1), ("skipped", 2**32)):
            with self.subTest(key=key, value=value):
                broken = json.loads(json.dumps(item))
                broken["queue"][key] = value
                self.reject(broken)
        for key in ("saved", "shuffle", "repeat"):
            broken = json.loads(json.dumps(item))
            del broken["queue"][key]
            self.reject(broken)

    def test_current_empty_queue(self):
        item = queued()
        item["queue"].update(kind="none", current=None, epoch=0, generation=0, auto_enabled=False,
                             can_next=False, saved=None, shuffle=False, repeat="off", skipped=0)
        self.assertFalse(module.project(wire(item), queue_status=True)["queue"]["current_present"])
        for key, value in (("saved", False), ("shuffle", True), ("repeat", "track")):
            broken = json.loads(json.dumps(item))
            broken["queue"][key] = value
            self.reject(broken)

    def test_only_queue_numbers_closed_enums_and_booleans_are_retained(self):
        item = queued()
        safe = module.project(wire(item), queue_status=True)
        self.assertEqual(safe, {"queue": {
            "schema": 1, "kind": "playlist", "error": None, "epoch": 2,
            "generation": 5, "enabled": True, "pending": False, "auto_enabled": True,
            "can_next": True, "can_previous": False, "current_present": True,
            "current_duration_ms": 222000}})
        encoded = json.dumps(safe)
        for private in ("PRIVATE", "spotify:", "instance_id", item["queue"]["instance_id"], "title", "artist"):
            self.assertNotIn(private, encoded)
        item["queue"]["current"]["duration_ms"] = None
        self.assertIsNone(module.project(wire(item), queue_status=True)["queue"]["current_duration_ms"])

    def test_exact_envelope_queue_and_current_fields_required(self):
        for path in ((), ("queue",), ("queue", "current")):
            item = queued(); view = item
            for part in path: view = view[part]
            view["unexpected"] = "PRIVATE"
            self.reject(item)
            for field in list(view):
                if field == "unexpected": continue
                item = queued(); view = item
                for part in path: view = view[part]
                del view[field]
                self.reject(item)

    def test_types_enums_and_u64_bounds(self):
        bad = [("schema", True), ("schema", 2), ("kind", "PRIVATE"),
               ("kind", []), ("instance_id", "PRIVATE"), ("instance_id", "A" * 32),
               ("instance_id", 1), ("error", "PRIVATE"), ("error", []),
               *((name, value) for name in ("epoch", "generation")
                 for value in (True, -1, 2**64, 1.5, "PRIVATE")),
               *((name, value) for name in module.QUEUE_BOOLEANS for value in (1, None, "PRIVATE"))]
        for name, value in bad:
            with self.subTest(name=name, value=value):
                item = queued(); item["queue"][name] = value; self.reject(item)
        for error in module.QUEUE_ERRORS:
            item = queued(); item["queue"]["error"] = error
            self.assertEqual(module.project(wire(item), queue_status=True)["queue"]["error"], error)
        for kind in module.QUEUE_KINDS - {"none"}:
            item = queued(); item["queue"].update(kind=kind, generation=2**64 - 1, epoch=2**64 - 1)
            self.assertEqual(module.project(wire(item), queue_status=True)["queue"]["kind"], kind)

    def test_private_metadata_is_validated_without_projection(self):
        for name, values in (("title", (None, 1, [])), ("artist", (None, True, {})),
                             ("duration_ms", (True, -1, 2**32, 1.5, "PRIVATE"))):
            for value in values:
                item = queued(); item["queue"]["current"][name] = value; self.reject(item)
        for value in (False, [], "PRIVATE"):
            item = queued(); item["queue"]["current"] = value; self.reject(item)

    def test_empty_enabled_and_disabled_queues_remain_distinct(self):
        for enabled in (True, False):
            item = queued()
            item["queue"].update(enabled=enabled, epoch=0, kind="none", generation=0,
                                 pending=False, auto_enabled=False, can_next=False,
                                 can_previous=False, current=None)
            safe = module.project(wire(item), queue_status=True)["queue"]
            self.assertEqual(safe["enabled"], enabled)
            self.assertFalse(safe["current_present"])
            for name, value in (("epoch", 1), ("generation", 1), ("pending", True),
                                ("auto_enabled", True), ("can_next", True), ("can_previous", True),
                                ("current", queued()["queue"]["current"])):
                changed = json.loads(json.dumps(item)); changed["queue"][name] = value
                self.reject(changed)

    def test_active_and_pending_invariants(self):
        for name, value in (("enabled", False), ("epoch", 0), ("current", None), ("pending", True)):
            item = queued(); item["queue"][name] = value; self.reject(item)
        item = queued(); item["queue"].update(pending=True, can_next=False)
        self.assertTrue(module.project(wire(item), queue_status=True)["queue"]["pending"])
        item["queue"]["can_previous"] = True; self.reject(item)

    def test_mode_framing_and_nested_duplicate_fences(self):
        for raw in (wire(fixture()), wire(completed()), wire(queued())[:-1],
                    wire(queued()) + b"\n", b" " * 8193 + wire(queued()),
                    wire(queued()).replace(b'"epoch": 2', b'"epoch": 2, "epoch": 2'),
                    wire(queued()).replace(b'"duration_ms": 222000', b'"duration_ms": 222000, "duration_ms": 222000')):
            with self.assertRaises(ValueError): module.project(raw, queue_status=True)
        with self.assertRaises(ValueError): module.project(wire(queued()), completion=True)
        with self.assertRaises(ValueError): module.project(wire(queued()))
        with self.assertRaises(ValueError): module.project(wire(queued()), completion=True, queue_status=True)

    def test_collector_never_saves_or_prints_private_reply_or_remote_errors(self):
        for broken in (False, True):
            item = queued()
            if broken: item["queue"]["kind"] = "PRIVATE_PROVIDER_ERROR"
            with tempfile.TemporaryDirectory() as temp:
                output = Path(temp).resolve() / "observation"
                argv = ["collector", "--host", "root@device", "--control", "/tmp/master",
                        "--helper", "/tmp/queue-status/catalog-status", "--queue-status", "--output", str(output)]
                proc = subprocess.CompletedProcess([], 0, wire(item), b"PRIVATE_STDERR")
                printed = io.StringIO()
                with mock.patch("sys.argv", argv), mock.patch.object(module.subprocess, "run", return_value=proc) as run, contextlib.redirect_stdout(printed):
                    self.assertEqual(module.main(), 1 if broken else 0)
                self.assertEqual(run.call_count, 2)
                self.assertEqual(run.call_args.args[0][-1], "/tmp/queue-status/catalog-status --queue-status")
                self.assertEqual(list(output.iterdir()), [output / "result.json"])
                saved = (output / "result.json").read_text()
                self.assertEqual(saved, printed.getvalue())
                for private in ("PRIVATE", "spotify:", "instance_id", item["queue"]["instance_id"], "title", "artist"):
                    self.assertNotIn(private, saved)
                result = json.loads(saved)
                self.assertEqual(result["event"], "disc_catalog_queue_status_v1")
                self.assertEqual(result["success"], not broken)
                self.assertEqual(output.stat().st_mode & 0o777, 0o700)
                self.assertEqual((output / "result.json").stat().st_mode & 0o777, 0o600)

    def test_c_transport_diff_is_only_fixed_request_mode_and_status_limit(self):
        here = Path(__file__).parent
        derivative = (here / "catalog_status.c").read_text()
        derivative = derivative.replace('static const char queue_request[] = "{\\"v\\":7,\\"command\\":\\"queue_status\\"}\\n";\n', "", 1)
        derivative = derivative.replace('    } else if (argc == 2 && !strcmp(argv[1], "--queue-status")) {\n        request = queue_request;\n        request_size = sizeof queue_request - 1;\n', "", 1)
        derivative = derivative.replace("char reply[32768];", "char reply[8192];", 1)
        # Digest of the original, pre-queue transport. It lives in the research
        # tree, outside this repository. Keep this guard usable in a clean clone.
        self.assertEqual(hashlib.sha256(derivative.encode()).hexdigest(),
                         "22c339f7f0a9e3f1a3262141fdccc849c8d2b03622ba5ab3a9c89ed5e37f3983")


if __name__ == "__main__":
    unittest.main()
