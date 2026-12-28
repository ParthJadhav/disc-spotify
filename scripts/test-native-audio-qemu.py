"""Run an offline MIPS audio fixture inside the networkless QEMU container."""
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

QEMU = ("qemu-mipsel", "-cpu", "P5600", "/tests", "--test-threads=1",
        "-Z", "unstable-options", "--force-run-in-process")


def run(seconds, *args, flags=None, check=True, **streams):
    # Keep the three-second kill grace period for unresponsive emulated children.
    command = ["timeout", "-k", "3", str(seconds), *QEMU, *args]
    env = {**os.environ, **flags} if flags else None
    result = subprocess.run(command, env=env, check=False, **streams)
    if check and result.returncode:
        sys.exit(result.returncode)
    return result


def recovery():
    group = "enrollment::session_recovery::"
    handoff = group + "wifi_resume_tests::wifi_real_epoch_handoff_restore_retry_exhaustion_and_controls"
    run(15, "--list", group)
    run(60, group, "--skip", handoff)
    # The MIPS harness cannot exec a second MIPS process. Start the child
    # here and check the diagnostics usually verified by its native parent.
    # The logger drops writes to a full pipe. Keep stderr on a regular file.
    with tempfile.TemporaryFile() as trace:
        child = run(420, "--exact", handoff, "--nocapture", check=False,
                    flags={"DISC_WIFI_TEST_CHILD": "1", "DISC_PLAYBACK_DIAGNOSTIC": "1"},
                    stderr=trace)
        trace.seek(0)
        if child.returncode:
            shutil.copyfileobj(trace, sys.stderr.buffer)
            sys.exit(1)
        check_recovery(trace)


def check_recovery(trace):
    required = {
        "restore", "paused", "pause_load", "stop_load", "logout_load", "invalid",
        "metadata", "track_unavailable", "scratch_memory", "network", "metadata_aborted",
        "audio_key_aborted", "audio_file_aborted", "aborted_exhausted", "exhausted",
        "offline", "pause_offline", "stop_offline", "expiry_auth", "expiry_load",
        "expiry_preflight", "expiry_publish", "long_restore", "unpause_expiry",
        "unpause_timeout_late", "unpause_timeout_expired", "invalid_many", "auth_refusal",
        "wake", "retry_now", "ended", "ended_late",
    }
    cases, contained = [], set()
    for raw in trace:
        line = raw.decode()
        if line.startswith("Wi-Fi regression case: "):
            cases.append(line.split(": ", 1)[1].strip())
        if line.startswith("{"):
            event = json.loads(line)
            if event.get("event") == "disc_playback_contained_v1" and event.get("kind") == 10:
                contained.add(event.get("phase"))
    missing = required.difference(cases)
    if missing:
        sys.exit("Missing Wi-Fi recovery cases: " + ", ".join(sorted(missing)))
    if len(set(cases)) != len(cases) or "" in cases:
        sys.exit("Duplicate or empty Wi-Fi recovery case")
    if not {"metadata", "audio_key", "audio_file"} <= contained:
        sys.exit("Missing Wi-Fi recovery diagnostics")
    print(f"Verified {len(cases)} Wi-Fi scenarios and all three playback failure phases")


def player_log(seconds, *args, flags=None):
    # disc_log reopens stdout with its own file offset. Both writers must
    # append so a libtest event cannot overwrite a diagnostic.
    with tempfile.TemporaryDirectory() as folder, (Path(folder) / "events").open("a+") as log:
        result = run(seconds, *args, "--format", "json", flags=flags, check=False,
                     stdout=log, stderr=subprocess.STDOUT)
        log.seek(0)
        return result.returncode, log.read()


def events(text):
    if "SYNTHETIC-SECRET-NOT-FOR-OUTPUT" in text:
        sys.exit("Private fixture text in player diagnostics")
    for line in text.splitlines():
        if line.startswith("{"):
            event = json.loads(line)
            if event.get("type") in ("test", "suite") and event.get("event") in ("failed", "ignored"):
                sys.exit("MIPS player test did not pass: " + event.get("name", "suite"))
            yield event


def player(filters):
    # Exclude the opt-in timings from the inventory and the run.
    selected = [
        *filters,
        "--skip", "catalog::queue_provider::spotify_queue_tests::queue_metadata_snapshot_cost",
        "--skip", "catalog::paging::replay_bound_tests::deep_pager_snapshot_cost",
    ]
    key = "playback::unplayable_tests::restore_preflight_emits_safe_key_failure_diagnostics"
    run(15, *selected, "--list")
    status, results = player_log(150, *selected, "--skip", key)
    child, trace = player_log(20, "--exact", key, "--nocapture",
                              flags={"DISC_KEY_DIAGNOSTIC_TEST_CHILD": "1"})
    if child:
        sys.exit("MIPS audio key fixture failed")
    for event in events(results):
        if event.get("type") == "test" and event.get("event") == "ok":
            print("test", event["name"], "... ok")
    if status:
        sys.exit(f"MIPS player fixtures exited with status {status}")

    causes, passed = set(), []
    for event in events(trace):
        if event.get("type") == "test" and event.get("event") == "ok":
            passed.append(event["name"])
        if event.get("event") == "qualification_audio_key_diagnostic" and event.get("kind") == 10:
            causes.add(event.get("cause"))
    if passed != [key] or not {"timeout", "channel", "other_core_error"} <= causes:
        sys.exit("Incomplete MIPS audio key diagnostics")
    print(f"test {key} ... ok")


def main(suite, filters):
    if suite == "player":
        player(filters)
    elif suite == "recovery":
        recovery()
    elif suite == "receiver":
        run(150, "--exact", *filters)
    elif suite == "decoder":
        run(15, "--list")
        run(90)
        run(60, "--nocapture", "--format", "terse", "--exact",
            "player::stream_seek::partial_download_seek_and_restore_match_replay",
            flags={"DISC_MIPS_STREAM_TIMING": "1"})
    elif suite == "seek":
        run(90)
        run(90, "--ignored", "--nocapture", "--format", "terse", "--exact",
            "demuxer::strict::native_envelope_tests::measure_buffered_long_seeks")
    elif suite == "audio":
        epoch = "scratch::tests::recovery_epochs_reuse_scratch"
        run(15, "--list", "fetch::receive::tests::interrupted_audio_")
        run(90, "--skip", epoch)
        run(15, "--exact", epoch, flags={"DISC_SCRATCH_EPOCH_TEST": "1"})
    else:
        sys.exit(f"Unknown MIPS audio suite: {suite}")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
