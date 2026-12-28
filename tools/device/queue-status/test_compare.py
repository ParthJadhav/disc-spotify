"""Offline comparisons are built only from complete, distinct trial reports."""
from copy import deepcopy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "compare_builds.py"


def fixture(build="a", ready=800):
    quiet = dict(samples=4, seconds=3.01, pcm_delta=0, nonzero_delta=0)

    def segment(ms):
        return dict(ready_ms=ms, seconds=3, pcm_delta=264600)

    sender = dict(event="disc_sender_timing_v1", packets=410, max_gap_us=22000, over_30_ms=0)
    return dict(event="disc_build_check_v1", success=True, restored=True,
                before=quiet.copy(), candidate=quiet.copy(), installed=quiet.copy(),
                build=dict(native=build * 12, helper="b" * 12, ui="c" * 12),
                playback=dict(start=segment(ready), resume=segment(450), seek_error_ms=5,
                              seek_ms=190, stop_ms=34, stopped=True, post_stop=quiet.copy()),
                timings=[dict(event="disc_select_first_pcm_v1", select_ms=ready - 20,
                              metadata_ms=100, key_ms=60, resolve_ms=60, stream_ms=70, load_first_pcm_ms=160),
                         sender, dict(sender, max_gap_us=32000, over_30_ms=1)])


class Compare(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.before = self.save("before", fixture())
        self.after = self.save("after", fixture("d", 615))

    def save(self, label, value):
        path = self.root / ("PRIVATE-" + label)
        path.write_text(value if isinstance(value, str) else json.dumps(value))
        return path

    def run_compare(self, before, after, ok=False):
        result = subprocess.run([sys.executable, "-I", "-B", str(SCRIPT), "--before", *before, "--after", *after],
                                capture_output=True, timeout=5)
        self.assertEqual(result.returncode, 0 if ok else 1, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertNotIn(b"PRIVATE", result.stdout)
        output = json.loads(result.stdout)
        self.assertIs(output["success"], ok)
        if not ok:
            self.assertEqual(set(output), {"event", "success", "reason"})
        return output

    def test_workload_matching_rejects_partial_mixed_and_inconsistent_reports(self):
        matched = dict(fixture(), workload_id="9" * 64, requested_seconds=3)
        newer = dict(fixture("d", 702), workload_id="9" * 64, requested_seconds=3)
        first = self.save("matched", matched)
        second = self.save("newer", newer)
        result = self.run_compare([first], [second], ok=True)
        self.assertIs(result["workload_verified"], True)
        self.assertNotIn("9" * 64, json.dumps(result))
        self.assertFalse(self.run_compare([self.before], [self.after], ok=True)["workload_verified"])
        self.assertEqual(self.run_compare([self.before], [second])["reason"], "mixed_workloads")
        for i, changes in enumerate((dict(workload_id="a" * 64), dict(requested_seconds=4),
                                     dict(workload_id=None), dict(requested_seconds=True),
                                     dict(workload_id="PRIVATE"), dict(requested_seconds=2))):
            self.run_compare([first], [self.save("bad-" + str(i), dict(newer, **changes))])
        for key in ("workload_id", "requested_seconds"):
            partial = newer.copy()
            del partial[key]
            self.run_compare([first], [self.save("bad", partial)])
        later = [self.save("long-a", dict(matched, requested_seconds=4)),
                 self.save("long-b", dict(newer, requested_seconds=4))]
        self.assertEqual(self.run_compare(later[:1], later[1:])["reason"], "incompatible_windows")

    def test_series_must_agree_on_profile_presence(self):
        first = dict(fixture(), workload_id="8" * 64, requested_seconds=3)
        second = dict(fixture("d"), workload_id="8" * 64, requested_seconds=3)
        for phase in ("start", "resume"):
            second["playback"][phase].update(cpu_percent_one_core=dict(ui=2, native=8, audio=1, player=4),
                rss_kib=dict(ui=8000, native=12000, audio=4800, player=9100), available_kib=32123)
        left, right = self.save("a", first), self.save("b", second)
        self.assertEqual(self.run_compare([left], [right])["reason"], "mixed_workloads")
        first["playback"] = second["playback"]
        result = self.run_compare([self.save("a", first)], [right], ok=True)
        self.assertTrue(result["workload_verified"])

    def test_comparisons_require_the_same_ui_restart_policy(self):
        first = self.save("service-old", dict(fixture(), service_only=True))
        second = self.save("service-new", dict(fixture("d", 615), service_only=True))
        self.assertEqual(self.run_compare([first], [self.after])["reason"], "mixed_trial_modes")
        self.assertEqual(self.run_compare([self.before], [self.after, second])["reason"], "mixed_trial_modes")
        self.assertTrue(self.run_compare([first], [second], ok=True)["service_only"])
        self.assertFalse(self.run_compare([self.before], [self.after], ok=True)["service_only"])
        legacy_copy = self.save("explicit-default", dict(fixture(), service_only=False))
        duplicate = self.run_compare([self.before, legacy_copy], [self.after])
        self.assertEqual(duplicate["reason"], "duplicate_report")
        for value in (1, "true", None):
            malformed = self.save("malformed", dict(fixture(), service_only=value))
            self.assertEqual(self.run_compare([malformed], [second])["reason"], "invalid_report")

    def packet_trial(self):
        value = fixture("d")
        detail = dict(max_gap_packet=76, padded_stop_gap_us=0, over_100_ms=1,
                      keepalives=0, max_keepalive_us=0, keepalive_error=0, max_after_keepalive_us=0)
        start, resume = value["timings"][1:]
        start.update(max_gap_us=106000, over_30_ms=1, receiver_ms=[1, 5, 10, 11, 12, 13],
                     packet_detail=detail)
        resume.update(max_gap_us=107000, over_30_ms=1, receiver_ms=[1, 3, 5, 9, 14, 14],
                      packet_detail=dict(detail, max_gap_packet=410, padded_stop_gap_us=107000,
                                         keepalives=1, max_keepalive_us=132000, max_after_keepalive_us=8800))
        return value

    def test_packet_positions_distinguish_stop_padding_and_after_options(self):
        data = self.packet_trial()
        after = self.save("d", data)
        metrics = self.run_compare([self.before], [after], ok=True)["metrics"]
        self.assertEqual(metrics["sender_gaps_over_30_ms"]["after"]["median"], 2)
        self.assertEqual(metrics["max_sender_gap_us"]["after"]["median"], 107000)
        for field, expected in (("start_packets", 410), ("start_max_gap_us", 106000),
                                ("start_max_gap_packet", 76), ("resume_max_gap_packet", 410),
                                ("resume_padded_stop_gap_us", 107000), ("resume_max_keepalive_us", 132000),
                                ("resume_max_after_keepalive_us", 8800),
                                ("resume_keepalives", 1), ("resume_gaps_over_100_ms", 1)):
            metric = metrics["sender_" + field]
            self.assertEqual(metric["after"]["median"], expected)
            self.assertIsNone(metric["median_delta"])
        for absent in ("start_padded_stop_gap_us", "start_keepalives", "start_max_keepalive_us",
                       "start_max_after_keepalive_us"):
            self.assertNotIn("sender_" + absent, metrics)
        data["timings"][1]["packet_detail"] = dict(max_gap_packet=76, padded_stop_gap_us=0, over_100_ms=1)
        # Equal, truncated gaps keep the first peak. The last packet can tie it.
        data["timings"][2]["packet_detail"].update(max_gap_packet=80, over_100_ms=2)
        data["timings"][2]["over_30_ms"] = 2
        metrics = self.run_compare([after], [self.save("tie", data)], ok=True)["metrics"]
        self.assertEqual(metrics["sender_resume_max_gap_packet"]["median_delta"], -330)
        self.assertNotIn("sender_start_keepalives", metrics)
        # A post-reply gap can also be the padded packet or the peak. Exact
        # threshold values may already have been rounded down to microseconds.
        for same in (107000, 30000):
            data = self.packet_trial()
            data["timings"][2]["packet_detail"]["max_after_keepalive_us"] = same
            self.run_compare([after], [self.save("same", data)], ok=True)

    def test_packet_counts_at_the_first_truncated_peak(self):
        for threshold in (30000, 100000):
            data = self.packet_trial()
            event = data["timings"][2]
            event.update(max_gap_us=threshold, over_30_ms=2 if threshold == 30000 else 3)
            details = event["packet_detail"]
            details.update(padded_stop_gap_us=threshold, max_gap_packet=410,
                           over_100_ms=0 if threshold == 30000 else 2,
                           max_after_keepalive_us=9000 if threshold == 30000 else 66000)
            self.run_compare([self.before], [self.save("last", data)])
            # Two intervals can reach this threshold if the first peak is
            # one packet earlier and the padded last packet ties it.
            details["max_gap_packet"] = 409
            self.run_compare([self.before], [self.save("penultimate", data)], ok=True)
            details["padded_stop_gap_us"] = 7000
            self.run_compare([self.before], [self.save("shorter", data)])

    def test_packet_details_reject_inconsistent_clocks_and_partial_pairs(self):
        for index, update in ((1, dict(max_gap_packet=True)), (1, dict(max_gap_packet=1)),
                              (1, dict(max_gap_packet=411)), (1, dict(padded_stop_gap_us=106001)),
                              (1, dict(over_100_ms=0)), (1, dict(over_100_ms=2)),
                              (1, dict(max_keepalive_us=1)), (1, dict(max_after_keepalive_us=10)),
                              (2, dict(keepalive_error=4)), (2, dict(keepalives=-1)),
                              (2, dict(max_after_keepalive_us=107001)), (2, dict(padded_stop_gap_us=8)),
                              (2, dict(max_after_keepalive_us=102000)), (2, dict(max_after_keepalive_us=30001)),
                              (2, dict(max_gap_packet=408)),
                              (2, dict(keepalives="PRIVATE"))):
            data = self.packet_trial()
            data["timings"][index]["packet_detail"].update(update)
            self.run_compare([self.before], [self.save("bad", data)])
        for over_30, over_100 in ((2, 1), (2, 2), (3, 1), (3, 3)):
            data = self.packet_trial()
            resume = data["timings"][2]
            resume["over_30_ms"] = over_30
            resume["packet_detail"].update(max_gap_packet=76, padded_stop_gap_us=105000,
                                            max_after_keepalive_us=66000, over_100_ms=over_100)
            self.run_compare([self.before], [self.save("three", data)])
        for key in ("packet_detail", "receiver_ms"):
            data = self.packet_trial()
            del data["timings"][2][key]
            self.run_compare([self.before], [self.save("half", data)])

    def test_receiver_steps_use_one_clock_per_start_and_resume(self):
        def save(name, build, connected, options):
            data = fixture(build)
            data["timings"][1]["receiver_ms"] = [connected, options, 90, 99, 132, 140]
            data["timings"][2]["receiver_ms"] = [1, 1, 4, 80, 80, 83]
            return self.save(name, data)

        before = [save("a1", "a", 12, 32), save("a2", "a", 44, 50), save("a3", "a", 22, 72)]
        after = [save("d1", "d", 1, 10)]
        metrics = self.run_compare(before, after, ok=True)["metrics"]
        # Individual OPTIONS times are 20, 6 and 50. Differences of
        # cumulative medians would incorrectly report 28.
        self.assertEqual(metrics["receiver_start_options_ms"]["median_delta"], -11)
        for metric, ms in (("start", 140), ("start_ready_connect", 22), ("start_announce", 40),
                           ("start_setup", 9), ("start_record", 33), ("start_volume", 8),
                           ("resume", 83), ("resume_options", 0), ("resume_setup", 76)):
            self.assertEqual(metrics[f"receiver_{metric}_ms"]["before"]["median"], ms)
        mixed = self.run_compare(before + [self.before], after, ok=True)["metrics"]
        self.assertIsNone(mixed["receiver_resume_ms"]["median_delta"])
        self.assertIsNotNone(mixed["sender_packets"]["median_delta"])

    def test_untrusted_receiver_clocks_need_two_monotonic_sequences(self):
        valid = [0, 1, 5, 150, 151, 154]
        for bad in (None, "PRIVATE", [0] * 5, [0] * 7, [1, 2, 1, 3, 4, 5],
                    [-1, 1, 2, 3, 4, 5], [False] * 6, valid[:5] + [4001]):
            data = fixture("d")
            data["timings"][1]["receiver_ms"] = valid
            if bad is not None:
                data["timings"][2]["receiver_ms"] = bad
            with self.subTest(bad=bad):
                self.run_compare([self.before], [self.save("bad", data)])

    def test_receiver_handshakes_fit_the_corresponding_playback_windows(self):
        for start, resume, pcm in ((161, 80, True), (801, 80, False), (80, 451, True)):
            with self.subTest(start=start, resume=resume):
                data = fixture("d")
                data["timings"][1]["receiver_ms"] = [start] * 6
                data["timings"][2]["receiver_ms"] = [resume] * 6
                if not pcm:
                    del data["timings"][0]
                self.run_compare([self.before], [self.save("bad", data)])

    def test_first_pcm_stages_are_paired_per_trial_and_distinct_from_final_stop(self):
        def run(label, build, decoded, ack):
            data = fixture(build)
            data["timings"][0].update(before_prepare_ms=29, stop_ms=14, scratch_ms=3,
                                      load_decoded_ms=decoded, pacer_ms=1, load_first_pcm_ms=ack)
            return self.save(label, data)

        # The median of the three writes is 10 ms. Subtracting the
        # separate load and decode medians would incorrectly give 20 ms.
        before = [run("b1", "a", 300, 320), run("b2", "a", 320, 321), run("b3", "a", 200, 210)]
        after = [run("a1", "d", 290, 292)]
        metrics = self.run_compare(before, after, ok=True)["metrics"]
        for key, value in dict(before_prepare_ms=29, selection_stop_ms=14, stop_ms=34,
                               scratch_ms=3, load_decoded_ms=300, pacer_ms=1).items():
            self.assertEqual(metrics[key]["before"]["median"], value)
        self.assertEqual(metrics["first_write_ms"]["median_delta"], -8)
        self.assertEqual(metrics["first_write_ms"]["before"]["median"], 10)
        mixed = self.run_compare(before + [self.before], after, ok=True)["metrics"]
        self.assertIsNone(mixed["load_decoded_ms"]["median_delta"])
        self.assertIsNone(mixed["first_write_ms"]["median_delta"])
        self.assertEqual(mixed["first_write_ms"]["before"]["n"], 3)
        self.assertIsNotNone(mixed["load_first_pcm_ms"]["median_delta"])
        old = fixture()
        del old["timings"][0]["resolve_ms"]
        metrics = self.run_compare([self.save("legacy", old)], after, ok=True)["metrics"]
        self.assertEqual(metrics["resolve_ms"]["before"], {"n": 0})
        self.assertIsNone(metrics["resolve_ms"]["median_delta"])
        self.assertEqual(metrics["load_first_pcm_ms"]["median_delta"], 132)

    def test_first_pcm_stages_reject_bad_clocks_and_untrusted_values(self):
        for patch in [dict(load_decoded_ms=161), dict(load_decoded_ms=159, pacer_ms=2),
                      dict(pacer_ms=161), dict(resolve_ms=71),
                      dict(load_first_pcm_ms=5000, load_decoded_ms=100),
                      dict(before_prepare_ms=7, stop_ms=8), dict(scratch_ms=False),
                      dict(pacer_ms="PRIVATE"), dict(load_decoded_ms=-1), dict(stop_ms=2**32)]:
            with self.subTest(keys=list(patch)):
                data = fixture("d")
                data["timings"][0].update(patch)
                self.run_compare([self.before], [self.save("bad", data)])

    def test_medians_keep_outliers_and_omit_incomplete_diagnostic_deltas(self):
        last = fixture("d", 608)
        last["timings"] = last["timings"][:2]
        last["private"] = "PRIVATE"
        trial = self.run_compare(
            [self.before, self.save("slow", fixture(ready=12500)), self.save("fast", fixture(ready=600))],
            [self.after, self.save("missing", last)], True)
        self.assertEqual(trial["changed"], ["native"])
        self.assertFalse(trial["workload_verified"])
        start = trial["metrics"]["start_ready_ms"]
        self.assertEqual(start["before"], dict(n=3, min=600, median=800, max=12500))
        self.assertEqual(start["after"]["median"], 611.5)
        self.assertEqual(start["median_delta"], -188.5)
        self.assertEqual(trial["metrics"]["select_to_pcm_ms"]["before"]["median"], 780)
        self.assertEqual(trial["metrics"]["metadata_ms"]["before"]["median"], 100)
        gap = trial["metrics"]["max_sender_gap_us"]
        self.assertEqual(gap["before"]["median"], 32000)
        self.assertEqual(gap["after"]["n"], 1)
        self.assertIsNone(gap["median_delta"])
        self.assertEqual(trial["metrics"]["sender_gaps_over_30_ms"]["before"]["median"], 1)
        self.assertEqual(trial["metrics"]["sender_packets"]["before"]["median"], 820)

    def test_resource_windows_preserve_units_and_missing_observations(self):
        first, second, third = fixture(), fixture("d", 608), fixture("d", 615)
        for report, percent, available in ((first, 44.06, 48068), (second, 31.01, 47892), (third, 0.8, 48120)):
            for window, value in ((report["candidate"], percent), (report["playback"]["post_stop"], 2.5)):
                window["cpu_percent_one_core"] = dict(ui=value, native=0.28, player=0, audio=0.3)
                window["rss_kib"] = dict(ui=7780, native=10148, player=15388, audio=3048)
                window["available_kib"] = available
        third["candidate"]["cpu_percent_one_core"]["publisher"] = 0.4
        third["candidate"]["rss_kib"]["publisher"] = 423
        third["candidate"]["cpu_percent_one_core"]["player"] = 105.25
        data = self.run_compare([self.save("high", first)],
                                [self.save("middle", second), self.save("low", third)], ok=True)["metrics"]
        self.assertEqual(data["idle_ui_cpu_pct"]["after"], dict(n=2, min=0.8, median=15.905, max=31.01))
        self.assertEqual(data["idle_ui_cpu_pct"]["median_delta"], -28.155)
        self.assertEqual(data["stopped_ui_cpu_pct"]["median_delta"], 0)
        self.assertEqual(data["idle_available_kib"]["before"]["median"], 48068)
        self.assertEqual(data["stopped_native_rss_kib"]["after"]["min"], 10148)
        self.assertEqual(data["idle_publisher_rss_kib"]["after"]["n"], 1)
        self.assertIsNone(data["idle_publisher_rss_kib"]["median_delta"])
        self.assertEqual(data["idle_player_cpu_pct"]["after"]["max"], 105.25)
        partial = self.run_compare([self.before], [self.save("recent", second)], ok=True)["metrics"]
        self.assertEqual(partial["stopped_player_cpu_pct"]["before"], dict(n=0))
        self.assertIsNone(partial["stopped_player_cpu_pct"]["median_delta"])
        first["candidate"]["cpu_percent_one_core"]["publisher"] = 0.35
        first["candidate"]["rss_kib"]["publisher"] = 449
        complete = self.run_compare([self.save("pub-a", first)], [self.save("pub-b", third)], ok=True)
        self.assertEqual(complete["metrics"]["idle_publisher_cpu_pct"]["median_delta"], 0.05)
        self.assertEqual(complete["metrics"]["idle_publisher_rss_kib"]["median_delta"], -26)

    def test_playing_windows_keep_start_and_resume_separate(self):
        first, second = fixture(), fixture("d")
        for run, start, resume in ((first, 8, 10), (second, 11, 9.5)):
            for phase, cpu in (("start", start), ("resume", resume)):
                run["playback"][phase].update(cpu_percent_one_core=dict(ui=2, native=cpu, audio=1, player=4),
                    rss_kib=dict(ui=8000, native=12000, audio=4800, player=9100), available_kib=32123)
        left, right = self.save("a", first), self.save("b", second)
        data = self.run_compare([left], [right], ok=True)["metrics"]
        self.assertEqual(data["start_native_cpu_pct"]["median_delta"], 3)
        self.assertEqual(data["resume_native_cpu_pct"]["median_delta"], -0.5)
        self.assertEqual(data["resume_available_kib"]["after"]["min"], 32123)
        self.assertNotIn("stopped_player_cpu_pct", data)
        mixed = self.run_compare([self.before], [right], ok=True)["metrics"]
        self.assertIsNone(mixed["resume_audio_rss_kib"]["median_delta"])
        for phase in ("start", "resume"):
            extra = deepcopy(second)
            extra["playback"][phase]["cpu_percent_one_core"]["publisher"] = 2
            extra["playback"][phase]["rss_kib"]["publisher"] = 421
            self.run_compare([left], [self.save("extra-role", extra)])
        del second["playback"]["resume"]["cpu_percent_one_core"]
        del second["playback"]["resume"]["rss_kib"]
        del second["playback"]["resume"]["available_kib"]
        self.run_compare([left], [self.save("half", second)])

    def test_partial_or_invalid_resources_do_not_silently_pass(self):
        for field, role, value in (("available_kib", None, -1), ("rss_kib", "ui", 0),
                                   ("cpu_percent_one_core", "ui", True), ("rss_kib", "PRIVATE", 1),
                                   ("cpu_percent_one_core", "ui", float("nan")),
                                   ("cpu_percent_one_core", "ui", -0.1), ("rss_kib", "publisher", 7)):
            report = fixture("d")
            sample = report["playback"]["post_stop"]
            sample.update(available_kib=48000, rss_kib=dict(ui=11, native=22, player=33, audio=44),
                          cpu_percent_one_core=dict(ui=40, native=1, player=1, audio=0))
            if role:
                sample[field][role] = value
            else:
                sample[field] = value
            self.run_compare([self.before], [self.save("bad", report)])
        report = fixture("d")
        report["candidate"]["available_kib"] = 36000
        self.run_compare([self.before], [self.save("partial", report)])

    def test_failed_unsafe_or_non_playback_reports_cannot_contribute(self):
        for location, key, value in [
            ((), "success", 1), ((), "restored", False), ((), "restore_error", "PRIVATE"),
            ((), "event", "disc_build_inspect_v1"), (("build",), "native", "PRIVATE"),
            (("installed",), "pcm_delta", 10), (("playback", "post_stop"), "nonzero_delta", 4),
            (("playback",), "stopped", False), (("playback",), "seek_error_ms", -1),
            (("playback", "start"), "ready_ms", True), (("playback", "resume"), "seconds", float("nan")),
            (("playback", "resume"), "pcm_delta", 0), (("timings", 1), "packets", 0),
        ]:
            with self.subTest(key=key):
                data = fixture("d")
                node = data
                for field in location:
                    node = node[field]
                node[key] = value
                self.run_compare([self.before], [self.after, self.save("bad", data)])

    def test_saved_input_cannot_mix_builds_repeat_trials_or_change_window_length(self):
        self.assertEqual(self.run_compare([self.before], [self.save("copy", fixture())])["reason"],
                         "duplicate_report")
        other = self.save("other", fixture("f"))
        self.assertEqual(self.run_compare([self.before, other], [self.after])["reason"], "mixed_builds")
        long = fixture("d")
        long["playback"]["start"].update(seconds=6, pcm_delta=529200)
        long["timings"][1]["packets"] = 781
        self.assertEqual(self.run_compare([self.before], [self.save("long", long)])["reason"],
                         "incompatible_windows")

    def test_rate_boundary_uses_the_controllers_millisecond_clock(self):
        data = fixture("d")
        data["playback"]["start"].update(seconds=4.4, pcm_delta=349272)
        data["timings"][1]["packets"] = 510
        result = self.run_compare([self.before], [self.save("edge", data)], True)
        self.assertEqual(result["metrics"]["start_window_ms"]["after"]["median"], 4400)

    def test_repeated_flags_keep_every_trial(self):
        slow = self.save("slow", fixture(ready=3100))
        extra = self.save("extra", fixture("d", 490))
        result = self.run_compare([slow, "--before", self.before], [extra, "--after", self.after], True)
        self.assertEqual(result["before_runs"], 2)
        self.assertEqual(result["after_runs"], 2)
        self.assertEqual(result["metrics"]["start_ready_ms"]["before"]["max"], 3100)

    def test_sender_events_need_enough_frames_and_consistent_gap_counts(self):
        for invalid in [dict(packets=374), dict(over_30_ms=410), dict(max_gap_us=29000),
                        dict(over_30_ms=0)]:
            data = fixture("d")
            data["timings"][2].update(invalid)
            self.run_compare([self.before], [self.save("invalid", data)])
        edge = fixture("d")
        edge["timings"][2].update(packets=375, max_gap_us=30000)
        self.run_compare([self.before], [self.save("valid", edge)], True)

    def test_reports_are_bounded_and_bad_input_is_not_echoed(self):
        data = json.dumps(fixture("d"))
        for invalid in ["PRIVATE", data + " " * 65536, data[:-1] + ', "restored":true}']:
            self.run_compare([self.before], [self.save("invalid", invalid)])
        link = self.root / "PRIVATE-link"
        link.symlink_to(self.after)
        self.run_compare([self.before], [link])
        self.run_compare([self.before], [self.root / "PRIVATE-missing"])
