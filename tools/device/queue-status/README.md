# A repeatable check on a real DISC

The coordinating session owns the DISC. Only run the observation after verifying
the running builds and the screen. Keep the SSH master and private captures
outside the repository. Use the authenticated master in `DISC_CONTROL` and
the same explicit `root@host` in `DISC_HOST`. No stored password is needed.

## One pass

1. Run the synthetic checks first. Build the probes with the project's
   [MIPS SDK](../../../docs/BUILDING.md). They are development tools only.
2. Record the uptime, active UI, service and helper hashes, battery/charging
   state, free RAM and space on /usr/data. Check that the service is signed in.
   Pick one reproducible action and keep the track, screen and duration the
   same on both builds. Keep volume and library membership unchanged.
3. Exercise the actual UI with [device_test.py](../device_test.py) and check the
   resulting screen. A successful input write alone cannot prove navigation.
   The glass is physically circular, 360×360. Allow at least 8 px around touch
   targets, 6 px around text and 36 px per target.
4. Once the state settles, check a stable window. The read-only example below
   expects idle, playing, then paused. Drive the transitions with verified
   taps. For a repeatable pass from a paused track, use the opt-in cycle below.
5. If a check fails, inspect the cause, add a failing fixture, and test the
   smallest change. Rebuild for MIPS, verify the running hashes and repeat the
   same action on the DISC. Check adjacent cases such as Next and Back. End
   test playback, remove temporary stages, and verify recovery. Record the
   sanitized result in [DEVICE-LOG](../../../docs/DEVICE-LOG.md). Review the
   change, tests and invocation together before merging through a PR.

```sh
python3 -I -B -m unittest discover -s tools/device/queue-status
scripts/build-device-tools.sh
python3 -I -B tools/device/check_player.py idle 5
# Select a test track and let it settle.
python3 -I -B tools/device/check_player.py playing 20
# Pause it on the DISC.
python3 -I -B tools/device/check_player.py paused 5
```

`check_player.py` checks the SSH master, then uses one SSH channel per
probe for upload, verification and execution. It verifies the probe's SHA-256 in a
private temporary RAM directory, opens the executable, removes the file
and directory, then runs it through the open descriptor. The kernel frees
the probe when the last process exits. An incomplete upload fails the hash
check. A shell exit trap covers failures before the directory is removed.

Use the exit status of the whole command. A lost SSH reply invalidates a
measurement. Reconnect and inspect playback before deciding whether to run
again. A failed upload or a forced kill during staging can leave a directory
matching `/tmp/disc-check.??????`. Confirm its contents and ownership before
removing it. Never retry an interrupted playback command blindly.

The measurement reads STATUS about once a second, checking the queue and
process identities at both ends. A steady track must stay on the same
playback generation with a running sink, increase PCM every sample, and
average within 10% of 88,200 interleaved samples per second. Paused, stopped
and idle counters must stay still. Loading, recovery, a natural track change,
a service restart or a changing queue invalidates the comparison. Use short
windows away from transitions. These are checks of sampled progress. They
cannot establish audibility, exclude brief stutters or measure packet timing.
Use [listen.py](../listen.py) and a quiet baseline for separate acoustic evidence.

The JSON reports CPU as a percentage of one core over the window and RSS and
available RAM in KiB at its end. The DACP publisher is a separate process
while playing. RSS can include shared pages. No raw response, track name,
account setting, boot ID or process ID goes in the report.

## Try a build and restore the installed software

Use a dedicated DISC with the supervised base installation, its original
helper and decoder aliases, an idle signed-in player and an authenticated
SSH master. Keep the physical controls free during the run. The command
plays audio at the current volume. Leave the session alone while a run or
recovery is in progress. The checks at handoff boundaries cannot lock out
concurrent physical input.

Run the relevant host tests first. Build the MIPS service, helper and
device tools. To test UI changes as well, build the UI and add `--with-ui`.
Use a fresh absolute path in a private location outside any checkout. Set
`PUBLIC_QUERY` to a public search phrase with a long enough Top tracks result.

```sh
trial="$(mktemp -d)/check"
python3 -I -B tools/device/check_build.py run "$trial" \
    --search "$PUBLIC_QUERY" --select-row 2 --seconds 3
```

The runner verifies each binary against its local build receipt. Rebuild
any changed component first. These receipts establish the exact bytes
tested, not the freshness of the build. The runner saves the original
UI privately, stages the candidate service and helper in RAM, checks
idle playback again, and switches the UI bindings. It runs the guarded
playback check below and attempts to return to the installed service and
UI. The final report separates playback results from restoration. It can
also include first PCM timing, slow input reads and per-window sender
gaps when the build provides them.

For a service change that works with the installed audio helper, add
`--service-only` to the run command. This stages only the service in RAM.
The UI stays running, so the runner skips the UI backup and both relaunches.
The service still restarts the audio helper from the base installation.
The report includes the hashes of the installed helper and UI. The comparison
tool refuses to mix these runs with runs that restart the UI, even if both
used identical files. Reports from before this option always restarted the UI.
The controller compares the UI process ID and start time across all three
idle checks. A UI restart invalidates the run. Recovery can still succeed.

The runner checks the installed helper and UI binding again after upload,
then checks the new service's helper argument, child process and executable
before playback. A mismatched binding stops the trial. Recovery uses the
mode in the receipt and never rebinds the UI in this mode. Use the default
run for changes to the helper, or `--with-ui` to also test the UI.

Add `--profile` to `check_build.py run` to measure the cost of playback.
Rebuild the device tools first. The same guard samples CPU and memory
once at each end of the two playing windows. The controller passes
the process IDs and start times from the candidate idle check to the
guard. They stay out of the report and the restore receipt. Stale
processes before selection prevent playback. A missing reading or a
replaced process during playback invalidates the measurements after
the guard finishes its normal Pause and Stop checks.

During startup the runner can wait up to two minutes for an empty,
idle player to recover its session. Other busy states keep the 35 s
limit. The report's `startup_wait_ms` measures the readiness check
after the RAM service starts, excluding upload and UI handoff.

If SSH breaks, reconnect to the same DISC. Once the first command has
exited, check which build is running with the **same** trial directory.

```sh
python3 -I -B tools/device/check_build.py inspect "$trial"
```

`inspect` checks the supervised player, helper, UI, decoder and UI
binding against the original installation before and after a three-second
idle observation. It uses the temporary status probes. It never switches
builds, starts playback, removes trial files or changes the receipt.
Its `disc_build_inspect_v1` result can confirm the running installation
even after a reboot. It always leaves `restored` false because the check
cannot certify cleanup. Keep the private backup if `same_boot` is false.
Never use an old receipt to change a new boot.

On the original boot, once playback has settled, finish an interrupted
return without replaying audio.

```sh
python3 -I -B tools/device/check_build.py restore "$trial"
```

Recovery checks the boot, installed and candidate files, service owner,
UI binding and playback state. It refuses to take over playing audio.
If it refuses, check the observed state before any further handoff.
For a failed return, `restore_step` identifies where verification stopped.
For example, `verify_ui` means the binding check after returning to the
installed service failed, while `release_native` means the binding was
verified but cleanup could not be confirmed. A completed playback window
alone never counts as a successful return. The labels contain no paths,
process IDs or remote output.
The private original UI copy is deleted after confirmed restoration.
Never commit the directory or include its contents in a bug report.
Record only sanitized measurements and build hashes in the device log.
Inspect the UI visually and check audible output separately.

### Compare completed trials offline

Redirect stdout from each `check_build.py run` to a separate JSON file
in a private directory outside the checkout. Use the same DISC, public
test track, row, duration and network conditions. Alternate builds to
reduce the effect of warming up. Retain the failed trials separately
and include their count in any reliability assessment.

For automatic matching, create one private directory with
`results=$(mktemp -d)` outside the checkout. Add `--series "$results"`
to every `check_build.py run` command in the comparison. Give each trial
its own new recovery directory. The first prepared result sets the track
even if playback later fails. The controller rejects a change of query,
row, requested seconds, profiling or service-only mode before staging.
If Search returns a different track ID, title, artist or duration, the
controller skips Select and attempts to restore the installation.

Keep the hidden series record private. It contains a random salt and
two digests. Neither the record nor the reports contain the query or
track details. A fresh directory starts an independent comparison.

```sh
python3 -I -B tools/device/compare_builds.py \
    --before "$results"/before-*.json --after "$results"/after-*.json
```

The comparison makes no connection. It requires successful playback,
idle checks and restoration, with one build per group. It rejects
duplicate reports and playback windows that cannot share a requested
duration. When all reports match one series, `workload_verified` is
true and both playback windows must fit the exact requested duration.
This checks the selected track and test settings. Network conditions,
the device and the audio encoding can still differ. The tool rejects a
mix of series or of matched and unmatched reports. Without `--series`,
comparisons still work and `workload_verified` stays false. Use repeated
trials to judge a change.

Each metric shows sample count, minimum, median and maximum. The delta
is the new median minus the old one. A missing diagnostic leaves the
delta null. Sender summaries need two windows covering the observed
samples. Gaps measure packet timing. First PCM ends when the helper
acknowledges the first audio data. Neither measures sound at the
headphones. Keep the reports private.

### Locate a long packet gap

Look at the individual run for each outlier. With two complete receiver
sessions and packet counters from both, the comparison also breaks out
`sender_start_*` and `sender_resume_*`. Read each phase separately.

- Compare `max_gap_packet` with `packets`. The former is the one-based
  number of the packet ending the first longest interval. If it is the
  final packet and `padded_stop_gap_us` equals `max_gap_us`, the peak
  ended at Stop's padded packet. An earlier packet can tie that interval.
  All gaps still count toward the totals.
- Check `gaps_over_100_ms` for other long intervals. `keepalives` counts
  periodic OPTIONS requests. `max_keepalive_us` measures an exchange,
  while `max_after_keepalive_us` measures a gap ending at the first
  packet after a successful reply. Audio can flow during the exchange.
  These maxima can come from different requests.

Missing padding and post-reply intervals are omitted. OPTIONS metrics
appear only when the helper recorded an exchange. Zero and absent counts
are indistinguishable on some older builds. Ambiguous traces still give
the available totals. Use the individual trial to match a packet number
to its timing. The two medians can come from different trials.

When tracing a slow selection, compare these stages across identical workloads.

| Metric | Interval |
| --- | --- |
| `before_prepare_ms` | Selection through the start of media preparation. Includes `selection_stop_ms` for stopping the previous track. The trial’s final Stop is `stop_ms`. |
| `scratch_ms` | Waiting for the previous temporary audio file to be released. |
| `load_decoded_ms` | Loading the prepared stream through the first decoded packet reaching the output. Includes starting the helper stream. |
| `first_write_ms` | From that packet to the first helper acknowledgement, including `pacer_ms`. Calculated within each trial before taking medians. |

The last two intervals make up `load_first_pcm_ms`. Storage resolution
is part of `stream_ms` and can run alongside the audio key request.
Adding all columns would double-count time. Builds without `resolve_ms`
or `load_decoded_ms` still contribute the timings they recorded.

For slow starts, check `receiver_start_ms` and `receiver_resume_ms`.
These measure how long the helper spent opening the receiver for the
selection and the later resume. Receiver startup is already part of the
wait for playback. Do not add it to the first PCM time.

The helper reports five cumulative checkpoints and a total in milliseconds.
The controller pairs the two successful starts with their Stop reports.
It keeps only those six numbers per handshake. The comparator subtracts
successive timestamps within each run before taking medians.

| Example metric | Work in this interval |
| --- | --- |
| `receiver_start_ready_connect_ms` | Wake the receiver, wait for readiness, connect and open local sockets |
| `receiver_start_options_ms` | Check receiver support |
| `receiver_start_announce_ms` | Describe the stream |
| `receiver_start_setup_ms` | Set up and validate transport |
| `receiver_start_record_ms` | Start the stream |
| `receiver_start_volume_ms` | Set initial volume and finish setup |

Replace `start` with `resume` for the second handshake. If the bounded
log tail fills, a trace is incomplete, or a flush or extra start makes
pairing ambiguous, the controller omits these measurements. A missing
measurement is different from a step that took less than one millisecond.

For resource comparisons, `idle_*` is the candidate before Search and
`stopped_*` is the same candidate after Stop. For example,
`idle_ui_cpu_pct` averages UI CPU over the quiet window as a percentage
of one core. Its delta is in percentage points. `stopped_native_rss_kib`
and `stopped_available_kib` are the service's resident memory and the
device's available memory at the end of that window. The player and
audio helper are separate processes. The publisher is optional. Its
delta is available only when it appears in that phase of every trial
on both sides.

With `--profile`, `start_*` covers the first playing window and
`resume_*` covers playback after the paused seek. For example,
`resume_native_cpu_pct` measures CPU used by the service between
the two samples. The four tracked processes are the UI, native
service, audio helper and system player. The optional publisher is
excluded from the two playing windows. Memory readings describe the
end of each window. They do not measure peak usage.

These short samples can include startup work. Compare like phases
across repeated runs. Older reports without resource samples still
contribute timing data. A partial sample or an unrecognized process
invalidates the run.

## Run a complete playback check

Use a dedicated, signed-in test DISC at a suitable listening level with
exclusive control. This changes the search page and playback queue and
**plays audio twice**. Pick a public search term and a 1-based Top tracks
row. The public term can appear in process arguments. Never use private
content. Build the device probes and connect the SSH master as above.

```sh
python3 -I -B tools/device/check_player.py qualify 3 --search "$PUBLIC_QUERY" --select-row 2
```

The duration is 3–10 seconds **per playing window**. Begin in Idle or
Stopped. The laptop resolves the public row and checks its duration.
The DISC requires a seek-capable service and at least 40 seconds beyond
the two windows. One local process selects the row, checks PCM progress,
pauses and checks for silence in the sample counters. It seeks forward
10 seconds while paused and requires a position within 250 ms. It resumes
once, checks progress again, pauses, stops, then checks that automatic
playback is disarmed. No library or volume writes are part of this check.

The laptop requires a further three seconds with no new PCM on the same
service, generation and queue. The report includes both window durations
and sample counts, absolute seek error, and CPU and memory **after Stop**.
The first ready time includes the device's selection checks and excludes
the host's search. The second begins at Resume. These are times until the
probe observed playing, including polling latency. They do not measure
sound reaching the speaker. Use the separate playing window for active CPU.

Only a successful report qualifies the run for repetition. Losing the SSH
channel can leave the local process running to its bounded Stop. A hangup
delivered to the process instead interrupts the sequence and requests Pause
if it still owns the playing generation. A pending Resume can include six
seconds of helper recovery and five seconds of startup. Wait for cleanup.
Check playback and the selected queue again after a lost connection. A
failed or missing report never authorizes blind replay. If the track is
paused, inspect ownership before issuing any further control.

## Start without a tap

Use a dedicated, signed-in test DISC at a suitable listening level with no
other controller. This changes the browser page and queue and **plays audio**.
Choose a public search query and a 1-based result in Top tracks. Search terms
can appear in process arguments. Keep private information out of them.

```sh
python3 -I -B tools/device/check_player.py start 3 --search "$PUBLIC_QUERY" --select-row 2 &&
python3 -I -B tools/device/check_player.py paused 5
```

Start accepts 3–10 seconds. The laptop checks idle or stopped playback,
opens Search and Top tracks through the local catalog socket and verifies
the duration at the resulting generation. Each call runs a freshly unlinked
`catctl`. Responses stay in memory. A known duration with at least 30 seconds
to spare is required. A changed page, failed search or paused player ends the
attempt before selection. Row order can vary between searches.

The temporary DISC probe checks the same service, playback, page and row
before sending Select. It expects a fresh radio queue with the selected
metadata and duration. A new player may reserve a generation before the load.
On a lost reply or hangup the probe still waits for this selection to commit
and tries to pause it. The wait is bounded to 90 seconds plus socket timeouts.
A service restart or a different queue invalidates ownership. Keep the DISC
exclusive for the whole check because Select itself only fences the catalog.

Success requires sample progress followed by a confirmed pause. The reported
time covers the progress window and excludes Search and loading. Check the
paused state separately after an interrupted connection, even if the command
printed no result. Investigate any unconfirmed playback before another run.
These checks exercise the native service. Use a verified screenshot and tap
for the on-screen path and a microphone for audible quality.

## Resume and pause without a person at the controls

Use an already paused test track with permission to play through the current
output at its current volume. Confirm the screen and builds before each pass.
The default checks above stay read-only. This command advances playback.

```sh
python3 -I -B tools/device/check_player.py cycle 10 --resume-paused
python3 -I -B tools/device/check_player.py paused 5
```

The first command runs a small program on the DISC. It uses the same socket
client as the UI and requires a stable paused track, an enabled queue and
more than the requested 3–60 seconds plus 20 seconds left on the track. It
resumes once, checks PCM every half second, pauses, and verifies one second
without further PCM. A pass requires progress within 10% of the expected rate
over the playing window, nonzero PCM growth and the same queue epoch. It
prints only the elapsed time and sample count. It never selects a track,
seeks, changes volume, or writes to the library.

The program attempts to pause even after a dropped resume reply, hangup or
termination signal. Controls stay bound to the original service and track.
`refused` means the preconditions failed or resume was declined. `failed_paused`
means the original generation was observed paused after a failed check.
A service failure, track change, forced kill or lost connection can prevent
confirmation. For `pause_unconfirmed` or any transport or cleanup error,
inspect playback and the temporary stage before another pass. Do not send a
control to a replacement track. Stop the test track after the final pass.

### Check one transition

For a separate transition test, first pause with 4–10 seconds left on an
armed queue that can advance, with repeat off. Make sure no other controller
will use the player during the test.

```sh
python3 -I -B tools/device/check_player.py advance 3 --resume-paused
python3 -I -B tools/device/check_player.py paused 5
```

This explicitly permits playback to move to the next generation in the same
queue. The DISC resumes the tail, checks progress, waits up to 30 seconds for
the next load, then measures 3–10 seconds on that track and pauses it. A
successful observation requires over 20 seconds of additional headroom on
the successor. A short track triggers an immediate pause attempt. A hangup
also triggers cleanup. If the same queue is still preparing the next track,
the guard can wait up to four minutes for the pending step before the
eight-second pause and confirmation window. The measurement still fails
if the step took over 30 seconds.
The player must still be reachable to confirm the outcome.

The test never sends Next. A simultaneous Next by another controller in the
same queue could look like an automatic transition. A new service, a new
queue or a jump of two or more generations is outside the guard's scope.
Treat a missing confirmation as a failed check and inspect actual playback
before continuing. Stop the test track when finished.

## Interrupted transfers

Run `scripts/test-native-audio-mips.sh` for the offline MIPS suite. With the
development DISC idle or stopped and the authenticated SSH master available,
the coordinating session can run the same command with `--device`. It builds
and tests locally first, checks free RAM and tmpfs space, then streams and
verifies the test executable in a private directory under `/tmp`.

The runner lists the interrupted-transfer cases in the compiled binary.
Each name must pass exactly once under QEMU and again on the optional
hardware run. Missing cases, substitutions and duplicate passes fail
the check. The separate scratch isolation test must pass before upload.

Only the interrupted-transfer tests run on the player. The HTTP responses
come from the DISC's own loopback interface. The checks cover exact byte
reassembly after a disconnect, repeat failure and bad ranges, cancellation,
a queued seek during a cooldown, a server that sends only headers, a lone
server disconnecting before byte zero, and cancellation before the first
data frame. No player restart, account or playback
is involved. The runner limits the test to 45 seconds and removes the stage
on exit. Record the printed hash and result. If SSH fails, check for a
leftover `/tmp/disc-fetch.*` directory after reconnecting before staging more
files. Check live playback separately.

## Return from a RAM build

Keep the original UI binary and its verified hash on the development Mac.
Finish playback before switching services. Use a fresh label for each build.
The runner checks the new binaries in RAM before retiring the previous service.
It streams a compressed upload when the host has gzip and the DISC has gunzip.
If a replacement fails to take the catalog socket, the runner can restart
the installed service after confirming the candidate exited. Successive RAM
runs remember whether the first one stopped the installed supervisor.

Redeploy the UI after switching native runs so the receiver guard uses
the active helper. A matching local and live UI hash still restarts the
process. The tool verifies the executable, inode, old owner, bindings,
watcher and a writable launch receipt first. `reused=1` means it kept
the live executable and used a temporary receipt in RAM. Existing
userdata backups stay intact. A different binary is compressed when the
DISC has gunzip, checked after decompression, then swapped with a backup.
If a normal launch fails the tool attempts to restore the old bindings.
Keep the Mac copy even with this protection. A disconnected SSH master
or power loss can leave a stage or an uncertain result.

For the base firmware, end a test with the exact label of the live RAM service.
This command requires the UI alias to point to the base installation in
`/opt/diskos/bin`. It refuses an updater-selected app, a disabled installation
or a different owner. After it succeeds, rebind the UI to the
installed helper. For example, after a run labelled `candidate1`, with the
original UI in `$ORIGINAL_UI`, run

```sh
tools/device/run-native.sh --restore candidate1 &&
    DISC_RUN=/tmp/disc-spotify-app tools/device/deploy-ui.sh restored1 "$ORIGINAL_UI"
```

Check the running hashes, the UI helper path, sign-in and idle playback
again. A helper still named by the UI stays in RAM until a later run can
reclaim it or the device reboots. If a transfer or SSH session breaks, inspect
the actual processes and bindings before repeating either command.

## Single reads

For an already staged temporary collector, `catalog_status.py` accepts
`--host`, `--control`, `--helper` and a new private `--output` directory.
Use no mode flag for STATUS, `--queue-status` for a queue observation, or
`--completion` for cached terminal evidence. The helper sends only these
three fixed v7 requests, checks the socket and root peer, and writes only
to a pipe within a 750 ms deadline. The host accepts STATUS frames up to
32,768 bytes and at most 8,192 bytes for the other replies. It accepts the
legacy and [current queue schemas](../../../native/CONTRACT-v8.md), validates
additive settings and discards them. Only the sanitized observation is saved.
