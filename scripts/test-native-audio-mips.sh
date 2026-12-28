#!/usr/bin/env bash
# One offline pass by default. --device repeats transfer, receiver or seek
# cases on a developer DISC. Player, decoder and recovery run only in QEMU.
set -euo pipefail
source "$(dirname "$0")/rust-build-common.sh"

suite=audio
crate=native
out=$ROOT/build/mips-audio-check
package=librespot-audio
if [[ ${1:-} == --player || ${1:-} == --decoder || ${1:-} == --recovery ]]; then
  [[ $# == 1 ]] || { echo "$1 runs only in QEMU with no additional arguments" >&2; exit 2; }
  suite=${1#--}
  if [[ $suite == decoder ]]; then package=librespot-playback; else package=disc-resident-service; fi
  shift
elif [[ ${1:-} == --receiver ]]; then
  suite=receiver
  crate=helper
  out=$ROOT/build/mips-bridge-check
  package=bridge
  shift
elif [[ ${1:-} == --seek ]]; then
  suite=seek
  package=symphonia-format-ogg
  shift
fi
case "$#:$*" in
  0:) ;;
  1:--device)
    [[ ${DISC_HOST:-} =~ ^root@[A-Za-z0-9.-]+$ && -n ${DISC_CONTROL:-} ]] ||
      { echo "Set DISC_HOST and DISC_CONTROL to the authenticated DISC" >&2; exit 2; }
    ssh_args=(-T -S "$DISC_CONTROL" -o BatchMode=yes -o ProxyCommand=false -o ConnectTimeout=5)
    ssh "${ssh_args[@]}" -O check "$DISC_HOST"
    ;;
  *) echo "usage: $0 [--seek | --receiver] [--device] | --player | --decoder | --recovery" >&2; exit 2 ;;
esac

mkdir -p "$out"
# Several suites share the SDK checks, Cargo output and artifact list.
# The shell keeps this file description open until it has a private copy.
exec 9>>"$out/.build.lock"
python3 -c 'import fcntl; fcntl.flock(9, fcntl.LOCK_EX)'
if [[ ${DISC_SKIP_FETCH:-0} != 1 ]]; then fetch_crate "$crate" "$out"; fi
# Keep the test harness out of the shipping build. Include the service package
# for the vendored TLS dependency used for cross compilation. Cargo's JSON
# identifies this invocation's executable even with stale files in target/.
run_mips_builder "$crate" "$out" sh -euc "$(cat <<'BUILD'
package=$1
suite=$2
if [ "$suite" = receiver ]; then
    # The helper uses unwinding in both the test and shipping profiles.
    set -- --test bridge
else
    set -- -p disc-resident-service -Z panic-abort-tests
    if [ "$package" = disc-resident-service ]; then
        set -- "$@" --bin "$package"
    else
        set -- "$@" --lib -p "$package"
    fi
fi
cargo test --offline --locked --release --no-run "$@" \
  -Z json-target-spec -Z build-std=std,panic_abort,test \
  --target /tmp/disc-target/$TARGET_NAME.json --message-format=json-render-diagnostics > /out/artifacts.jsonl
binary=/out/disc-$suite-fixtures
python3 - "$package" "$binary" "$suite" <<'PY'
import json
import shutil
import sys

target = sys.argv[1] if sys.argv[3] in ("player", "recovery") else sys.argv[1].replace("-", "_")
with open("/out/artifacts.jsonl") as lines:
    binary, = (a["executable"] for a in map(json.loads, lines)
               if a["reason"] == "compiler-artifact" and a.get("executable")
               and a["target"]["name"] == target and a["profile"]["test"])
shutil.copy(binary, sys.argv[2])
PY
/stage/sdk/bin/$SDK_TRIPLE-strip --strip-all "$binary"
python3 /source/scripts/check-mips-elf.py --float "$DISC_FLOAT" "$binary"
BUILD
)" fixture "$package" "$suite"
run=$(mktemp -d "$out/run.XXXXXXXX")
binary=$run/disc-$suite-fixtures
trap 'rm -f "$binary"; rmdir "$run"' EXIT
cp -p "$out/disc-$suite-fixtures" "$binary"
exec 9>&-
sha=$(shasum -a 256 "$binary" | cut -d' ' -f1)
echo "MIPS $suite fixture $sha"

check_seeks() {
  # Require the same seven positions on the same stream for both readers.
  # Row counts alone also accept a repeated row in place of a missing one.
  awk '
    $1 == "seek_fixture" {
      profile = n < 7 ? "Exact" : "SpotifyZeroAlign4V1"
      i = n % 7
      if (!n) total = $5
      if (NF != 7 || $2 != ("profile=" profile) || $3 != ("index=" i) ||
          $4 != (i % 2 ? "percent=80" : "percent=90") ||
          $5 != total || $5 !~ /^total_bytes=[1-9][0-9]*$/ ||
          $6 !~ /^read_bytes=[0-9]+$/ || $7 !~ /^elapsed_us=[0-9]+$/) bad = 1
      n++
    }
    END { if (bad || n != 14) exit 1 }
  ' <<<"$1" || { echo "Invalid or incomplete seek measurements" >&2; return 1; }
}

# Restrict the service harness to in-process fixtures with no live account.
filters=(catalog::library_browser::discovery_tests:: catalog::library_browser::filter_tests::
  catalog::library_browser::tests:: catalog::paging:: catalog::collection::
  catalog::queue_provider:: enrollment::queue_actor:: enrollment::library_browser_fixtures::
  enrollment::v8_fixtures:: enrollment::lyrics_seek:: playback::selection_lookup_tests::
  playback::unplayable_tests:: enrollment::audio_containment:: resident_player::audio_containment::
  native_player::resilience_tests:: resident_player::resilience_tests::
  resident_player::wifi_resume_decoder_tests:: resident_player::v8_position_tests:: pacing::immediate_tests::
  pcm_conversion_fixtures::rounded_packets_match_the_reference resident_player::seek_tests::)

# Only the listed synthetic peers can run on the DISC. The integration
# binary also contains unrelated DACP tests which spawn subprocesses.
if [[ $suite == receiver ]]; then
  filters=(
    performance_tests::keepalive_timing_counts_only_the_next_packet_and_resets_at_flush
    performance_tests::locate_long_holds_at_the_padded_stop_packet_or_inside_the_track
    performance_tests::packet_timing_counts_strict_thresholds_and_excludes_seek_holds
    performance_tests::packet_timing_cannot_grow_a_full_report_or_change_the_default
    performance_tests::client_is_disconnected_before_waiting_for_publisher_teardown
    performance_tests::start_watch_leaves_pipelined_data_intact_and_detects_shutdown
    performance_tests::readiness_reconnects_only_once_before_the_first_reply_byte
    performance_tests::keepalive_uses_the_original_deadline_even_while_data_keeps_arriving
    performance_tests::keepalive_expiring_during_packetization_prevents_a_late_datagram
    performance_tests::fragmented_keepalive_still_checks_status_sequence_and_exact_framing
    performance_tests::idle_stream_is_terminal_with_the_existing_deadline_code
    performance_tests::timing_is_drained_and_validated_resend_is_still_refused
    performance_tests::audio_blocks_reuse_one_buffer_without_reading_into_the_next_request
    performance_tests::one_header_byte_starts_the_short_request_budget
    performance_tests::split_start_and_pcm_frames_stay_aligned
    performance_tests::invalid_headers_and_truncated_data_cannot_publish_old_samples
    performance_tests::receiver_refusal_wins_over_ready_pcm
    performance_tests::ack_obeys_cancellation_and_backpressure_without_duplicate_writes
  )
  # QEMU 7.2 returns the host errno via SO_ERROR on an asynchronous
  # refusal. The DISC and native Linux fixtures must check both cases.
  hardware_cases=("${filters[@]}"
    performance_tests::replacement_helper_switches_modes_only_for_a_refused_connection
    performance_tests::receiver_refusal_retries_once_activated_only_for_a_live_start
  )
fi
check_receiver() {
  local output=$1 name
  shift
  for name in "$@"; do
    grep -Fxq "test $name ... ok" <<<"$output" ||
      { echo "Missing MIPS receiver check for $name" >&2; return 1; }
  done
}

# Under QEMU the test binary cannot exec a second MIPS process. Run the
# scratch isolation case separately, in the same fresh state as its child.
qemu=$(docker --context "$DOCKER_CONTEXT" run --rm --network none --cpus 1 \
  --memory 128m --memory-swap 128m --pids-limit 64 --cap-drop ALL \
  --security-opt no-new-privileges:true -e RUSTC_BOOTSTRAP=1 -v "$binary:/tests:ro" "$IMAGE" sh -euc '
    suite=$1
    shift
    case "$suite" in
      receiver) set -- --exact "$@" ;;
      player)
        # Keep opt-in snapshot timings out of both the inventory and the run.
        set -- "$@" --skip catalog::queue_provider::spotify_queue_tests::queue_metadata_snapshot_cost \
          --skip catalog::paging::replay_bound_tests::deep_pager_snapshot_cost ;;
      *) set -- ;;
    esac
    set -- qemu-mipsel -cpu P5600 /tests --test-threads=1 -Z unstable-options --force-run-in-process "$@"
    if [ "$suite" = recovery ]; then
      group=enrollment::session_recovery::
      handoff=${group}wifi_resume_tests::wifi_real_epoch_handoff_restore_retry_exhaustion_and_controls
      timeout -k 3 15 "$@" --list "$group"
      timeout -k 3 60 "$@" "$group" --skip "$handoff"
      # The native test spawns itself for process-wide service settings.
      # Under emulation, start that child here in a fresh QEMU process.
      trace=$(mktemp ./wifi-recovery.XXXXXX)
      DISC_WIFI_TEST_CHILD=1 DISC_PLAYBACK_DIAGNOSTIC=1 \
        timeout -k 3 420 "$@" --exact "$handoff" --nocapture 2>"$trace" ||
        { cat "$trace" >&2; rm -f "$trace"; exit 1; }
      # Keep diagnostics out of the libtest inventory and reproduce the
      # checks normally made by the native parent before reporting success.
      python3 -I -B - "$trace" <<\PY
import json, sys

required = set("""
    restore paused pause_load stop_load logout_load invalid metadata track_unavailable
    scratch_memory network metadata_aborted audio_key_aborted audio_file_aborted
    aborted_exhausted exhausted offline pause_offline stop_offline expiry_auth
    expiry_load expiry_preflight expiry_publish long_restore unpause_expiry
    unpause_timeout_late unpause_timeout_expired invalid_many auth_refusal
    wake retry_now ended ended_late
""".split())
cases, contained = [], set()
with open(sys.argv[1]) as trace:
    for line in trace:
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
PY
      rm -f "$trace"
      exit 0
    fi
    if [ "$suite" = decoder ]; then
      timeout -k 3 15 "$@" --list
      timeout -k 3 90 "$@"
      # Keep the paced loopback and the correctness pass in separate
      # processes. Only the two known transfer profiles emit measurements.
      DISC_MIPS_STREAM_TIMING=1 timeout -k 3 60 "$@" --nocapture --format terse \
        --exact player::stream_seek::partial_download_seek_and_restore_match_replay
      exit 0
    fi
    if [ "$suite" = player ]; then
      key=playback::unplayable_tests::restore_preflight_emits_safe_key_failure_diagnostics
      timeout -k 3 15 "$@" --list
      # disc_log writes directly, even during a captured test. JSON keeps
      # each result on its own line. Append from both writers since disc_log
      # reopens stdout and advances a separate file offset.
      results=$(mktemp ./player.XXXXXX)
      player_status=0
      timeout -k 3 150 "$@" --skip "$key" --format json >>"$results" 2>&1 || player_status=$?
      # The native parent launches a second copy of itself and inspects
      # its output. Under QEMU run only that child in a fresh process.
      trace=$(mktemp ./key-diagnostics.XXXXXX)
      DISC_KEY_DIAGNOSTIC_TEST_CHILD=1 timeout -k 3 20 qemu-mipsel -cpu P5600 /tests \
        --test-threads=1 -Z unstable-options --force-run-in-process \
        --exact "$key" --nocapture --format json >>"$trace" 2>&1 ||
        { echo "MIPS audio key fixture failed" >&2; exit 1; }
      python3 -I -B - "$trace" "$key" "$results" "$player_status" <<\PY
import json, sys
from pathlib import Path


def events(path):
    text = Path(path).read_text()
    if "SYNTHETIC-SECRET-NOT-FOR-OUTPUT" in text:
        sys.exit("Private fixture text in player diagnostics")
    for line in text.splitlines():
        if line.startswith("{"):
            event = json.loads(line)
            if event.get("type") in ("test", "suite") and event.get("event") in ("failed", "ignored"):
                sys.exit("MIPS player test did not pass: " + event.get("name", "suite"))
            yield event


for event in events(sys.argv[3]):
    if event.get("type") == "test" and event.get("event") == "ok":
        print("test", event["name"], "... ok")
if sys.argv[4] != "0":
    sys.exit("MIPS player fixtures exited with status " + sys.argv[4])

causes, passed = set(), []
for event in events(sys.argv[1]):
    if event.get("type") == "test" and event.get("event") == "ok":
        passed.append(event["name"])
    if event.get("event") == "qualification_audio_key_diagnostic" and event.get("kind") == 10:
        causes.add(event.get("cause"))
if passed != [sys.argv[2]] or not {"timeout", "channel", "other_core_error"} <= causes:
    sys.exit("Incomplete MIPS audio key diagnostics")
print(f"test {passed[0]} ... ok")
PY
      rm -f "$trace" "$results"
      exit 0
    fi
    if [ "$suite" = receiver ]; then
      timeout -k 3 150 "$@"
      exit 0
    fi
    if [ "$suite" = seek ]; then
      # Run all strict Ogg checks in a separate process before timing.
      timeout -k 3 90 "$@"
      timeout -k 3 90 "$@" --ignored --nocapture --format terse --exact demuxer::strict::native_envelope_tests::measure_buffered_long_seeks
      exit 0
    fi
    epoch=scratch::tests::recovery_epochs_reuse_scratch
    timeout -k 3 15 "$@" --list fetch::receive::tests::interrupted_audio_
    timeout -k 3 90 "$@" --skip "$epoch"
    DISC_SCRATCH_EPOCH_TEST=1 timeout -k 3 15 "$@" --exact "$epoch"
  ' fixtures "$suite" "${filters[@]}") || { printf '%s\n' "$qemu" >&2; exit 1; }
printf '%s\n' "$qemu"
if [[ $suite == decoder || $suite == player || $suite == recovery ]]; then
  # Compare each selected test with the compiled inventory. A passing
  # result from a different case in the same group cannot replace it.
  listed=$(awk '$2 == "test" && sub(/:$/, "", $1) {print $1}' <<<"$qemu" | LC_ALL=C sort -u)
  passed=$(awk '$1 == "test" && $3 == "..." && $4 == "ok" {print $2}' <<<"$qemu" | LC_ALL=C sort)
  [[ $listed == "$passed" ]] || { echo "Incomplete MIPS $suite results" >&2; exit 1; }
fi
if [[ $suite == decoder ]]; then
  for guard in native_forward_and_reverse_seeks_match_full_replay_pcm_and_evidence \
               long_track_seek_and_initial_position_restore_decode_at_ninety_percent \
               native_envelope_rejects_nonzero_or_oversized_suffix_and_exact_stays_exact; do
    grep -Fxq "decoder::symphonia_decoder::native_envelope_tests::$guard" <<<"$listed" ||
      { echo "Missing MIPS decoder check for $guard" >&2; exit 1; }
  done
  grep -Fxq "player::stream_seek::partial_download_seek_and_restore_match_replay" <<<"$listed" ||
    { echo "Missing MIPS partial download check" >&2; exit 1; }
  awk '
    $1 == "stream_fixture" {
      if (!n) spec = "action=seek seconds=180 delay_ms=120 kib_s=4096"
      else spec = "action=restore seconds=60 delay_ms=180 kib_s=512"
      # The final page rounds duration up by less than 5120/44100 s.
      # At 90% this adds at most 104 ms to the nominal target.
      nominal = n ? 54000 : 162000
      target = substr($8,11) + 0
      landing = substr($9,11) + 0
      if (NF != 11 || ($2 " " $3 " " $4 " " $5) != spec ||
          $6 !~ /^bytes=[1-9][0-9]*$/ || substr($6,7) + 0 <= 245760 ||
          $7 !~ /^requests=[1-9][0-9]*$/ || substr($7,10) + 0 < 2 ||
          $8 !~ /^target_ms=[1-9][0-9]*$/ || $9 !~ /^landed_ms=[1-9][0-9]*$/ ||
          target < nominal || target > nominal + 104 || landing > target || target - landing > 24 ||
          $10 !~ /^pcm_samples=[1-9][0-9]*$/ || $11 !~ /^elapsed_us=[1-9][0-9]*$/) bad = 1
      n++
    }
    END { if (bad || n != 2) exit 1 }
  ' <<<"$qemu" || { echo "Incomplete MIPS stream measurements" >&2; exit 1; }
  exit 0
fi
if [[ $suite == recovery ]]; then
  handoff=enrollment::session_recovery::wifi_resume_tests::wifi_real_epoch_handoff_restore_retry_exhaustion_and_controls
  grep -Fxq "$handoff" <<<"$listed" ||
    { echo "Missing MIPS Wi-Fi service handoff" >&2; exit 1; }
  ordinary=$(grep -Fxv "$handoff" <<<"$listed" || :)
  for group in wifi_resume_tests boot_recovery_tests resilience_backoff_tests; do
    grep -q "^enrollment::session_recovery::${group}::" <<<"$ordinary" ||
      { echo "Missing MIPS recovery cases for $group" >&2; exit 1; }
  done
  exit 0
fi
if [[ $suite == player ]]; then
  grep -Fxq 'pcm_conversion_fixtures::rounded_packets_match_the_reference' <<<"$listed" ||
    { echo "Missing MIPS PCM conversion case" >&2; exit 1; }
  for group in "${filters[@]}"; do
    grep -q "^test $group.* \.\.\. ok$" <<<"$qemu" ||
      { echo "Missing MIPS player cases for $group" >&2; exit 1; }
  done
  exit 0
fi
receiver_tests=
if [[ $suite == receiver ]]; then
  check_receiver "$qemu" "${filters[@]}"
  receiver_tests="${hardware_cases[*]}"
fi
if [[ $suite == seek ]]; then
  for guard in native_repeated_reverse_seeks_match_replay_and_bound_io \
               checkpoint_skips_split_packets_and_resumes_before_another_split \
               reverse_seek_preserves_limits_and_checks_the_unseen_suffix; do
    grep -Fxq "test demuxer::strict::native_envelope_tests::$guard ... ok" <<<"$qemu" ||
      { echo "Missing MIPS seek check for $guard" >&2; exit 1; }
  done
  check_seeks "$qemu"
fi
if [[ $suite == audio ]]; then
  # libtest can exit successfully with no matches. Use the test binary
  # itself as the inventory, including when a build adds transfer cases.
  check_transfers() {
    local passed
    passed=$(awk '/^test fetch::receive::tests::interrupted_audio_[a-z0-9_]+ \.\.\. ok$/ {print $2}' <<<"$1" |
      LC_ALL=C sort)
    [[ $passed == "$expected_transfers" ]] || { echo "Incomplete $2 transfer results" >&2; return 1; }
  }
  expected_transfers=$(awk '/^fetch::receive::tests::interrupted_audio_[a-z0-9_]+: test$/ {sub(/:$/, "", $1); print $1}' <<<"$qemu" |
    LC_ALL=C sort -u)
  [[ $(wc -l <<<"$expected_transfers") -ge 8 ]] || { echo "Missing transfer inventory" >&2; exit 1; }
  grep -Fxq 'test scratch::tests::recovery_epochs_reuse_scratch ... ok' <<<"$qemu" ||
    { echo "Missing scratch isolation check" >&2; exit 1; }
  check_transfers "$qemu" emulator
fi
[[ ${1:-} == --device ]] || exit 0

# One session owns the directory through cleanup, even on a partial upload.
# The DISC has no timeout command. Keep the test process bounded on-device.
remote=$(cat <<'REMOTE'
set -eu
umask 077
ulimit -c 0
[ ! -L /tmp ] && grep -q ' /tmp tmpfs ' /proc/mounts || exit 3
minimum=28000
if [ "$suite" = seek ]; then minimum=56320; fi
check_memory() {
    awk -v minimum="$minimum" '/^MemAvailable:/ && $2 >= minimum {ok=1} END {exit !ok}' /proc/meminfo
}
check_memory || exit 3
df -k /tmp | awk '$NF == "/tmp" && $4 >= 16000 {ok=1} END {exit !ok}'
d=$(mktemp -d /tmp/disc-fetch.XXXXXX)
pid=
cleanup() {
    if [ -n "$pid" ] && [ "$(readlink "/proc/$pid/exe")" = "$d/run" ]; then
        kill -TERM "$pid" 2>/dev/null || :
    fi
    rm -f "$d/run"
    rmdir "$d"
}
trap cleanup EXIT
trap 'exit 4' INT HUP TERM
gzip -dc > "$d/run"
test "$(sha256sum "$d/run" | cut -d' ' -f1)" = "$sha"
chmod 500 "$d/run"
if [ "$suite" = seek ]; then
    check_memory || exit 3
    set -- --ignored --nocapture --format terse --exact demuxer::strict::native_envelope_tests::measure_buffered_long_seeks
elif [ "$suite" = receiver ]; then
    [ -n "$receiver_tests" ] || exit 3
    set -- --exact $receiver_tests
else
    set -- fetch::receive::tests::interrupted_audio_
fi
TMPDIR="$d" RUSTC_BOOTSTRAP=1 "$d/run" --test-threads=1 -Z unstable-options --force-run-in-process "$@" &
pid=$!
n=0
while kill -0 "$pid" 2>/dev/null; do
    [ "$n" -lt 45 ] || exit 5
    sleep 1
    n=$((n+1))
done
wait "$pid"
pid=
REMOTE
)
result=$(gzip -1c < "$binary" | ssh "${ssh_args[@]}" "$DISC_HOST" "sha=$sha; suite=$suite; receiver_tests='$receiver_tests'; $remote") ||
  { printf '%s\n' "$result" >&2; exit 1; }
printf '%s\n' "$result"
if [[ $suite == seek ]]; then check_seeks "$result"; exit 0; fi
if [[ $suite == receiver ]]; then check_receiver "$result" "${hardware_cases[@]}"; exit 0; fi
check_transfers "$result" DISC
