"""Replay MIPS runner output offline with synthetic observations."""
import json
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

RUNNER = Path(__file__).resolve().parents[1] / "test-native-audio-mips.sh"
RUN_ORDER = {
    "audio": ["list", "checks", "scratch"],
    "decoder": ["list", "checks", "stream"],
    "player": ["list", "checks", "key"],
    "receiver": ["checks"],
    "recovery": ["recovery-list", "recovery-unit", "recovery-flow"],
    "seek": ["checks", "measurements"],
}
REFUSALS = [
    "receiver_refusal_retries_once_activated_only_for_a_live_start",
    "replacement_helper_switches_modes_only_for_a_refused_connection",
]


def receiver_names():
    bridge = (RUNNER.parents[1] / "helper/tests/bridge.rs").read_text()
    return re.findall(r"#\[test\]\s+fn (\w+)\(\)", bridge)


CHECKS = [
    "native_repeated_reverse_seeks_match_replay_and_bound_io",
    "checkpoint_skips_split_packets_and_resumes_before_another_split",
    "reverse_seek_preserves_limits_and_checks_the_unseen_suffix",
]
GUARDS = ["test demuxer::strict::native_envelope_tests::" + name + " ... ok" for name in CHECKS]
ROWS = [
    f"seek_fixture profile={profile} index={i} percent={percent} total_bytes=28247382 "
    "read_bytes=64512 elapsed_us=300"
    for profile in ("Exact", "SpotifyZeroAlign4V1")
    for i, percent in enumerate((90, 80, 90, 80, 90, 80, 90))
]
STREAM = "player::stream_seek::partial_download_seek_and_restore_match_replay"
RECOVERY = "enrollment::session_recovery::"
HANDOFF = RECOVERY + "wifi_resume_tests::wifi_real_epoch_handoff_restore_retry_exhaustion_and_controls"
KEY_TEST = "playback::unplayable_tests::restore_preflight_emits_safe_key_failure_diagnostics"


def recovery_cases():
    source = (RUNNER.parents[1] / "native/service/src/session_recovery.rs").read_text()
    handoff = source.split("async fn " + HANDOFF.split("::")[-1] + "()", 1)[1]
    return re.findall(r'"([a-z0-9_]+)"', handoff.split("for case in [", 1)[1].split("]", 1)[0])


STREAM_ROWS = [
    ("stream_fixture action=seek seconds=180 delay_ms=120 kib_s=4096 bytes=7066896 "
     "requests=7 target_ms=162042 landed_ms=162028 pcm_samples=6144 elapsed_us=2019000"),
    ("stream_fixture action=restore seconds=60 delay_ms=180 kib_s=512 bytes=2358060 "
     "requests=5 target_ms=54000 landed_ms=53986 pcm_samples=6144 elapsed_us=4800000"),
]


class MipsReports(unittest.TestCase):
    def run_check(self, local, remote=None, *, expect_upload=False, mode="seek", inventory=(), diagnostics=(), overlap=False):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "runner").write_bytes(RUNNER.read_bytes())
            (root / "scripts").mkdir()
            driver = RUNNER.with_name("test-native-audio-qemu.py")
            (root / "scripts" / driver.name).write_bytes(driver.read_bytes())
            # Replace the shared build entry points and both transports. No
            # container or SSH session is created, including in --device mode.
            (root / "rust-build-common.sh").write_text("""
ROOT=$PWD
DOCKER_CONTEXT=test
IMAGE=test
DISC_SKIP_FETCH=1
DISC_HOST=root@fixture.invalid
DISC_CONTROL=unused
check_lock() {
    if [[ ! -f overlap ]]; then return; fi
    python3 - "$out/.build.lock" "$1" <<'PY'
import fcntl, sys
with open(sys.argv[1], "a") as lock:
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        held = False
    except BlockingIOError:
        held = True
    if held != (sys.argv[2] == "build"):
        sys.exit("unexpected build lock state at " + sys.argv[2])
PY
}
run_mips_builder() {
    check_lock build || return 3
    [[ $1 != helper || $suite == receiver ]] || return 3
    [[ $suite != decoder || $package == librespot-playback ]] || return 3
    [[ $suite != player && $suite != recovery || $package == disc-resident-service ]] || return 3
    printf fixture > "$2/disc-$suite-fixtures"
}
docker() {
    local mounted= stdin=
    while [[ $# -gt 0 && $1 != python3 ]]; do
        if [[ $1 == *:/tests:ro ]]; then mounted=${1%:/tests:ro}; fi
        if [[ $1 == -i ]]; then stdin=1; fi
        shift
    done
    [[ $# -gt 0 && $stdin == 1 ]] || return 3
    if [[ -f overlap ]]; then
        # Simulate a second build after hashing, before QEMU opens the mount.
        check_lock run || return 3
        printf newer > "$out/disc-$suite-fixtures"
        [[ $(cat "$mounted") == fixture ]] || { echo mixed-build >&2; return 3; }
    fi
    PATH="$ROOT:$PATH" "$@"
}
ssh() {
    if [[ $suite == decoder || $suite == player || $suite == recovery ]]; then echo unexpected-ssh >> order; return 3; fi
    if [[ $* == *"-O check"* ]]; then return 0; fi
    echo upload >> order
    printf '%s' "${!#}" > command
    [[ $(gzip -dc) == fixture ]] || return 3
    cat remote
}
""")
            # Run the actual driver. Stand in for its QEMU commands.
            timer = root / "timeout"
            timer.write_text("""#!/bin/sh
printf '%s' "$*" > emulator
case " $* " in
  *" --list enrollment::session_recovery:: "*) echo recovery-list >> order; cat inventory ;;
  *" enrollment::session_recovery:: --skip enrollment::session_recovery::wifi_resume_tests::wifi_real_epoch_handoff_restore_retry_exhaustion_and_controls "*)
    test -z "$DISC_WIFI_TEST_CHILD" || exit 3
    echo recovery-unit >> order; grep '^test ' local | grep -v '::wifi_real_epoch_' || : ;;
  *" --exact enrollment::session_recovery::wifi_resume_tests::wifi_real_epoch_handoff_restore_retry_exhaustion_and_controls --nocapture "*)
    test "$DISC_WIFI_TEST_CHILD" = 1 && test "$DISC_PLAYBACK_DIAGNOSTIC" = 1 || exit 3
    echo recovery-flow >> order; grep '^test .*::wifi_real_epoch_' local || :
    # A nonblocking diagnostic writer can lose events when a pipe fills.
    python3 -I -B -c 'import os, stat; assert stat.S_ISREG(os.fstat(2).st_mode)' || exit 3
    cat trace >&2 ;;
  *" --list fetch::receive::tests::interrupted_audio_ "*) echo list >> order; cat inventory ;;
  *" --list "*) echo list >> order; cat inventory ;;
  *" --skip playback::unplayable_tests::restore_preflight_emits_safe_key_failure_diagnostics --format json "*)
    test -z "$DISC_KEY_DIAGNOSTIC_TEST_CHILD" || exit 3
    echo checks >> order; cat local
    if grep -q "^timeout$" local; then exit 124; fi ;;
  *" --exact playback::unplayable_tests::restore_preflight_emits_safe_key_failure_diagnostics --nocapture --format json "*)
    test "$DISC_KEY_DIAGNOSTIC_TEST_CHILD" = 1 || exit 3
    echo key >> order
    # Player diagnostics append through a separate descriptor. The next
    # libtest event must not overwrite them at an earlier file offset.
    python3 -I -B -c 'import fcntl, os; assert fcntl.fcntl(1, fcntl.F_GETFL) & os.O_APPEND' || exit 3
    cat trace ;;
  *" --exact player::stream_seek::partial_download_seek_and_restore_match_replay "*)
    test "$DISC_MIPS_STREAM_TIMING" = 1 || exit 3
    echo stream >> order; grep '^stream_fixture ' local || : ;;
  *" --exact scratch::"*) echo scratch >> order; grep '^test scratch::' local || : ;;
  *" --skip scratch::"*) echo checks >> order; grep '^test fetch::' local || : ;;
  *" --ignored "*) echo measurements >> order; grep '^seek_fixture ' local ;;
  *) echo checks >> order; grep '^test ' local || : ;;
esac
""")
            timer.chmod(0o700)
            (root / "local").write_text("\n".join(local) + "\n")
            (root / "inventory").write_text("\n".join(inventory) + "\n")
            (root / "trace").write_text("\n".join(diagnostics) + "\n")
            if overlap:
                (root / "overlap").touch()
            args = ["bash", "runner"]
            if mode != "audio":
                args.append("--" + mode)
            if remote is not None:
                args.append("--device")
                (root / "remote").write_text("\n".join(remote))
            result = subprocess.run(args, cwd=root, capture_output=True, text=True, timeout=8, check=False)
            self.assertEqual(list(root.glob("build/*/run.*")), [], result.stderr)
            if mode in ("decoder", "player", "recovery") and remote is not None:
                self.assertFalse((root / "order").exists())
                return result
            expected = RUN_ORDER[mode] + (["upload"] if expect_upload else [])
            self.assertTrue((root / "order").exists(), result.stderr)
            self.assertEqual((root / "order").read_text().splitlines(), expected, result.stderr)
            if mode == "receiver":
                emulator = (root / "emulator").read_text()
                names = receiver_names()
                self.assertIn("--exact", emulator.split())
                self.assertCountEqual(re.findall(r"performance_tests::(\w+)", emulator),
                                      [name for name in names if name not in REFUSALS])
                if expect_upload:
                    command = (root / "command").read_text()
                    self.assertIn("set -- --exact $receiver_tests", command)
                    self.assertCountEqual(re.findall(r"performance_tests::(\w+)", command), names)
            return result

    def test_player_checks_search_pcm_and_all_selected_cases_offline(self):
        names = [group + "::example" for group in (
            "catalog::collection", "catalog::library_browser::discovery_tests",
            "catalog::queue_provider", "enrollment::queue_actor", "enrollment::v8_fixtures",
            "enrollment::lyrics_seek", "playback::selection_lookup_tests", "resident_player::seek_tests",
            "catalog::library_browser::tests", "catalog::library_browser::filter_tests",
            "catalog::paging", "enrollment::library_browser_fixtures", "enrollment::audio_containment",
            "resident_player::audio_containment", "resident_player::wifi_resume_decoder_tests",
            "native_player::resilience_tests", "resident_player::resilience_tests",
            "pacing::immediate_tests", "resident_player::v8_position_tests", "playback::unplayable_tests",
        )] + [KEY_TEST, "pcm_conversion_fixtures::rounded_packets_match_the_reference",
             "enrollment::queue_actor::another_example"]
        causes = [json.dumps({"event": "qualification_audio_key_diagnostic", "cause": cause, "kind": 10})
                  for cause in ("timeout", "channel", "other_core_error")]

        def outcome(name, event="ok"):
            return json.dumps({"type": "test", "event": event, "name": name})

        summary = outcome(KEY_TEST)

        def check(rows, included=names, trace=causes + [summary], extra=()):
            events = [outcome(name) for name in rows if name != KEY_TEST]
            return self.run_check([causes[0], *events, *extra], mode="player",
                                  inventory=[f"{name}: test" for name in included], diagnostics=trace)

        ok = check(names[::-1])
        self.assertEqual(ok.returncode, 0, ok.stderr)
        self.assertNotIn("qualification_audio_key_diagnostic", ok.stdout + ok.stderr)
        self.assertNotEqual(check(names, extra=["timeout"]).returncode, 0)
        failure = check(names, extra=[outcome(names[-1], "failed")])
        self.assertNotEqual(failure.returncode, 0)
        self.assertIn(names[-1], failure.stderr)
        failed_suite = json.dumps({"type": "suite", "event": "failed"})
        self.assertNotEqual(check(names, extra=[failed_suite]).returncode, 0)
        for conflict in (failed_suite, outcome(KEY_TEST, "ignored"), outcome(KEY_TEST, "failed")):
            self.assertNotEqual(check(names, trace=causes + [summary, conflict]).returncode, 0)
        self.assertNotEqual(check(names[:-1], extra=[outcome(names[-1], "ignored")]).returncode, 0)
        self.assertEqual(check(names[:-1]).returncode, 1)
        self.assertEqual(check(names[:-1] + names[:1]).returncode, 1)
        self.assertEqual(check(names[:-2], names[:-2]).returncode, 1)
        for missing in (names[0], names[1], names[8], names[12], names[15], KEY_TEST):
            partial = [name for name in names if name != missing]
            self.assertEqual(check(partial, partial).returncode, 1)
        for bad in (causes, causes[1:] + [summary], causes + [outcome("other")],
                    causes + [summary, summary], causes + [outcome(KEY_TEST, "ignored")],
                    causes + ["SYNTHETIC-SECRET-NOT-FOR-OUTPUT", summary]):
            result = check(names, trace=bad)
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn("SYNTHETIC-SECRET", result.stdout + result.stderr)
        self.assertNotEqual(self.run_check([], [], mode="player").returncode, 0)

    def test_recovery_requires_its_own_process_inventory_and_containment_diagnostics(self):
        names = [RECOVERY + group + "::example" for group in (
            "wifi_resume_tests", "boot_recovery_tests", "resilience_backoff_tests",
        )] + [HANDOFF]
        phases = [json.dumps({"event": "disc_playback_contained_v1", "phase": p, "kind": 10})
                  for p in ("audio_file", "metadata", "audio_key")]
        cases = [f"Wi-Fi regression case: {name}" for name in recovery_cases()]

        def check(rows=names, listed=names, trace=cases + phases):
            return self.run_check([f"test {name} ... ok" for name in rows], mode="recovery",
                                  inventory=[f"{name}: test" for name in listed], diagnostics=trace)

        self.assertEqual(check().returncode, 0)
        self.assertEqual(check(names[:-1]).returncode, 1)
        self.assertEqual(check(names[:-1] + names[:1]).returncode, 1)
        self.assertEqual(check(names[1:], names[1:]).returncode, 1)
        self.assertEqual(check(names[:-1], names[:-1]).returncode, 1)
        self.assertEqual(check(trace=cases[:-1] + cases[:1] + phases).returncode, 1)
        wrong_case = [case.replace("pause_offline", "unrelated_case") for case in cases]
        self.assertEqual(check(trace=wrong_case + phases).returncode, 1)
        for phase in phases:
            wrong = [p.replace("10", "1") if p == phase else p for p in phases]
            self.assertEqual(check(trace=cases + wrong).returncode, 1)
        self.assertEqual(self.run_check([], [], mode="recovery").returncode, 2)

    def test_decoder_requires_pcm_comparison_and_every_listed_case_offline(self):
        prefix = "decoder::symphonia_decoder::native_envelope_tests::"
        names = [prefix + name for name in (
            "native_forward_and_reverse_seeks_match_full_replay_pcm_and_evidence",
            "long_track_seek_and_initial_position_restore_decode_at_ninety_percent",
            "native_envelope_rejects_nonzero_or_oversized_suffix_and_exact_stays_exact",
        )] + [STREAM, "player::tests::another_case"]
        tests = [f"test {name} ... ok" for name in names]
        inventory = [f"{name}: test" for name in names]

        def check(rows, listed=inventory, timing=STREAM_ROWS):
            return self.run_check(rows + timing, inventory=listed, mode="decoder")

        self.assertEqual(check(tests[::-1]).returncode, 0)
        self.assertEqual(check(tests[:-1]).returncode, 1)
        self.assertEqual(check(tests[:-1] + tests[:1]).returncode, 1)
        self.assertEqual(check(tests[1:], inventory[1:]).returncode, 1)
        self.assertEqual(check(tests[:-2], inventory[:-2]).returncode, 1)
        self.assertEqual(check([], []).returncode, 1)
        for bad in ([], STREAM_ROWS[:1], STREAM_ROWS * 2, STREAM_ROWS[::-1],
                    STREAM_ROWS[:1] * 2,
                    [STREAM_ROWS[0].replace("162042", "18000").replace("162028", "17990"), STREAM_ROWS[1]],
                    [STREAM_ROWS[0], STREAM_ROWS[1].replace("54000", "54105").replace("53986", "54103")],
                    [row.replace("landed_ms=162028", "landed_ms=162017") for row in STREAM_ROWS],
                    [row.replace("landed_ms=53986", "landed_ms=54001") for row in STREAM_ROWS],
                    [row.replace("requests=7", "requests=1") for row in STREAM_ROWS],
                    [row.replace("pcm_samples=6144", "pcm_samples=0") for row in STREAM_ROWS],
                    [row.replace("elapsed_us=2019000", "elapsed_us=-1") for row in STREAM_ROWS]):
            with self.subTest(timing=bad):
                self.assertEqual(check(tests, timing=bad).returncode, 1)
        self.assertEqual(self.run_check(tests, tests, mode="decoder").returncode, 2)

    def test_compiled_transfers_must_match_both_runs_by_name(self):
        names = [f"fetch::receive::tests::interrupted_audio_case_{i}" for i in range(12)]
        tests = [f"test {name} ... ok" for name in names]
        scratch = ["test scratch::tests::recovery_epochs_reuse_scratch ... ok"]
        inventory = [f"{name}: test" for name in names]
        local = tests + scratch

        def check(before, after, *, upload=False, listed=inventory):
            return self.run_check(before, after, expect_upload=upload, mode="audio", inventory=listed)

        self.assertEqual(check(local, None).returncode, 0)
        self.assertEqual(check(local, tests[::-1], upload=True).returncode, 0)
        for bad in [tests[:8], tests[1:] + [tests[-1]], tests + [tests[0]],
                    tests[1:] + [tests[0].replace("case_0", "another_case")]]:
            self.assertEqual(check(bad + scratch, tests).returncode, 1)
            self.assertEqual(check(local, bad, upload=True).returncode, 1)
        self.assertEqual(check(tests, tests).returncode, 1)
        self.assertEqual(check(local, tests, listed=[]).returncode, 1)
        self.assertEqual(check(tests[:7] + scratch, tests[:7], listed=inventory[:7]).returncode, 1)

    def test_receiver_requires_each_selected_case_and_both_real_refusals(self):
        names = receiver_names()
        all_rows = [f"test performance_tests::{name} ... ok" for name in names]
        local = [row for row, name in zip(all_rows, names) if name not in REFUSALS]
        self.assertEqual(len(local), 18)
        self.assertEqual(self.run_check(local, mode="receiver").returncode, 0)
        self.assertEqual(self.run_check(local, all_rows, mode="receiver", expect_upload=True).returncode, 0)
        duplicate = local[1:] + [local[-1]]
        self.assertEqual(self.run_check(duplicate, all_rows, mode="receiver").returncode, 1)
        for name in REFUSALS:
            missing = [row for row in all_rows if name not in row]
            result = self.run_check(local, missing, mode="receiver", expect_upload=True)
            self.assertEqual(result.returncode, 1)
            self.assertIn(name, result.stderr)

    def test_another_build_cannot_replace_the_tested_or_uploaded_executable(self):
        result = self.run_check(GUARDS + ROWS, ROWS, expect_upload=True, overlap=True)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_offline_checks_are_required_before_upload(self):
        valid = GUARDS + ROWS
        self.assertEqual(self.run_check(valid).returncode, 0)
        self.assertEqual(self.run_check(valid, ROWS, expect_upload=True).returncode, 0)
        for i in range(len(GUARDS)):
            result = self.run_check(valid[:i] + valid[i + 1:], ROWS)
            self.assertEqual(result.returncode, 1)
            self.assertIn("Missing MIPS seek check", result.stderr)

    def test_both_passes_reject_bad_measurements(self):
        for invalid in [
            ROWS[:-1],
            [ROWS[0]] + ROWS[:-1],
            [ROWS[1], ROWS[0]] + ROWS[2:],
            [ROWS[0].replace("percent=90", "percent=80")] + ROWS[1:],
            [ROWS[0].replace("elapsed_us=300", "elapsed_us=-2")] + ROWS[1:],
            ROWS[:-1] + [ROWS[-1].replace("28247382", "30000000")],
            ROWS[:-1] + [ROWS[-1].split("read_bytes=")[0]],
        ]:
            for result in (self.run_check(GUARDS + invalid, ROWS),
                           self.run_check(GUARDS + ROWS, invalid, expect_upload=True)):
                self.assertEqual(result.returncode, 1)
                self.assertIn("Invalid or incomplete seek measurements", result.stderr)
