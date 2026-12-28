# Check a real DISC

Only the coordinating session operates the device. Use a dedicated, signed-in
DISC and an authenticated SSH master. Set `DISC_HOST` to the matching `root@host`
and `DISC_CONTROL` to its socket. Keep the socket, reports, backups and captures
outside the checkout. Keep the physical controls and other clients idle.

**If SSH drops during playback or a build switch, do not repeat the command.**
Wait for the guard to finish, reconnect and inspect playback, queue ownership
and the installed binaries. For a build trial, [keep its directory](#recover-an-interrupted-trial).

| Goal | Tool | Effect |
| --- | --- | --- |
| [Observe a stable window](#one-pass) | `check_player.py idle`, `playing`, `paused` or `stopped` | Reads state for 3–120 s |
| [Select one track](#playback-checks) | `check_player.py start` | Changes Search and the queue, plays, then pauses |
| [Test a paused seek](#playback-checks) | `check_player.py qualify` | Plays twice, then stops |
| [Resume a paused track](#playback-checks) | `check_player.py cycle` or `advance` | Pauses the same track or its successor |
| [Try a local build](#try-a-build-and-restore-the-installed-software) | `check_build.py run` | Changes the running software, plays twice and attempts restoration |
| [Compare reports](#compare-completed-trials-offline) | `compare_builds.py` | Offline |
| [Check interrupted transfers](#interrupted-transfers) | `scripts/test-native-audio-mips.sh` | Offline unless given `--device` |
| [Undo a manual RAM deployment](#return-from-a-ram-build) | `run-native.sh --restore` | Restarts the installed service |

## One pass

Run from the repository root. Run synthetic checks before building the
development probes with the [MIPS SDK](../../../docs/BUILDING.md).

```sh
python3 -I -B -m unittest discover -s tools/device/queue-status
scripts/build-device-tools.sh
python3 -I -B tools/device/check_player.py idle 5
# Select a test track on the DISC and wait for playback to settle.
python3 -I -B tools/device/check_player.py playing 20
# Pause the track on the DISC.
python3 -I -B tools/device/check_player.py paused 5
```

- Record uptime, running UI, service and helper hashes, battery and charging
  state, free RAM and space on `/usr/data`. Match the track, screen, duration
  and network across builds. Leave volume and library membership alone.
- Verify each UI transition on screen with [device_test.py](../device_test.py).
  The display is **physically circular, 360×360**. Targets must be at least
  36 px with at least 8 px of edge clearance. Text needs at least 6 px.
- Use the command's exit status. The probe samples STATUS about once a second
  and checks queue and process identity at both ends. Playing requires one
  generation, a running sink, progress every sample and an average within 10%
  of 88,200 interleaved samples/s. Quiet states require stationary counters.
  Loading, recovery, queue changes and restarts invalidate the window.
- Check sound separately with [listen.py](../listen.py) and a quiet baseline.
  PCM counters cannot prove audibility or exclude brief stutters.
- On failure, reproduce it with a fixture, retest the smallest change on MIPS
  and repeat the action and adjacent cases on the DISC. End test playback,
  verify recovery and log only sanitized observations and build hashes in
  [DEVICE-LOG](../../../docs/DEVICE-LOG.md). Review the diff, tests and invocation together.

Keep raw responses, account details, track names, boot IDs and process IDs
out of reports. Each probe verifies the SSH master and uses one channel to upload into
private RAM, check SHA-256, open the executable, unlink it and run through its
open descriptor. A trap handles incomplete uploads. After a forced kill, verify
ownership and contents of any `/tmp/disc-check.??????` directory before cleanup.

## Playback checks

**These commands play at the current volume.** Pick one check. For Search,
start idle or stopped and use a public `PUBLIC_QUERY` of 1–96 printable bytes
without outer spaces. The query can appear in process arguments. Top tracks
rows are numbered 1–20 and can change between searches.

| Command after `python3 -I -B tools/device/check_player.py` | Preconditions and result |
| --- | --- |
| `start 3 --search "$PUBLIC_QUERY" --select-row 2` | 3–10 s. Needs a known duration at least 30 s longer than the window. Confirms Pause. |
| `qualify 3 --search "$PUBLIC_QUERY" --select-row 2` | 3–10 s per window. Needs seek support and at least 40 s beyond both windows. Confirms Stop and a disarmed queue. |
| `cycle 10 --resume-paused` | 3–60 s. Needs a paused track, enabled queue and more than 20 s beyond the window. Confirms Pause without changing the queue epoch. |
| `advance 3 --resume-paused` | 3–10 s on the successor. Start paused with 4–10 s left, automatic advance armed, a next track and repeat off. The successor needs more than 20 s beyond the window. |

Search checks the page generation and duration through temporary `catctl`
probes. On the DISC one guard rechecks the service, playback, page and row
before Select, then verifies the new radio queue, metadata and duration.
A new player may reserve a generation before loading. On a lost Select reply,
the guard waits up to 90 s plus socket timeouts for the selection and tries
to pause it. Select fences only the catalog, so exclusive control matters.

`qualify` pauses after the first window, checks stationary counters and seeks
10 s forward. The seek has 12 s to finish with at most 250 ms of position
error. The guard resumes once, measures the second window, pauses and stops.
The host then requires three quiet seconds on the same service, generation
and queue. A valid Stop receipt can survive a failed final check.
**Only a successful report passes.**

`cycle` samples every half second, checks rate and nonzero PCM growth, then
verifies one second without further PCM. `advance` waits for natural completion
and exactly one successor in the same queue. It never sends Next. A concurrent
Next could mimic completion. A transition over 30 s fails even if cleanup
succeeds. A short successor triggers an immediate pause attempt.

### Lost replies and cleanup

The guard tries to pause only the selection it owns after a lost reply,
hangup or termination signal. A lost channel can also leave `qualify` running
through Stop. Allow for pending Resume (6 s recovery plus 5 s startup).
For `advance`, cleanup can wait four minutes for a pending step before the
8 s pause and confirmation window. A restart, new queue, second successor
or forced kill can prevent confirmation.

- `refused` means preconditions failed or the requested action was declined.
  `failed_paused` means the guard confirmed Pause after a failure.
- After `pause_unconfirmed`, any transport or cleanup error or a missing
  report, inspect the actual state and stage before proceeding. Never send
  cleanup controls to a replacement track.
- Verify Pause with `python3 -I -B tools/device/check_player.py paused 5`
  when applicable. Stop the owned test track after the final pass.

## Try a build and restore the installed software

Start **idle** on the supervised base installation with its original helper
and decoder aliases. Build the changed components and probes first. The
runner checks build receipts against the exact bytes being staged. It cannot
detect stale builds. Give each trial a fresh absolute recovery path outside
the checkout. This runs the full `qualify` sequence at the current volume.

```sh
trial="$(mktemp -d)/check"
python3 -I -B tools/device/check_build.py run "$trial" \
    --search "$PUBLIC_QUERY" --select-row 2 --seconds 3
```

| Mode | Staged components | UI handling |
| --- | --- | --- |
| Default | Service and helper in RAM | Saves the installed UI privately and restarts it with each helper binding |
| `--with-ui` | Also tests the built UI | Backs up the installed UI before switching |
| `--service-only` | Service in RAM, installed helper restarted | No UI backup or relaunch. The controller checks the installed binding, helper path, executable and child process. A changed UI PID or start time across the three idle checks invalidates the run. |

The runner checks idle before and after switching, runs playback and attempts
restoration. `startup_wait_ms` covers readiness after service launch, excluding
upload and UI handoff. Empty idle session recovery gets up to two minutes.
Other busy states get 35 s. Check both `success` and `restored`.

Add `--profile` to sample CPU and memory at the boundaries of both playing
windows. The guard privately checks the candidate's idle process IDs and start
times before selection. A stale identity prevents playback. A replacement or
missing sample during playback invalidates the result after normal cleanup.

### Recover an interrupted trial

Keep the private directory and backup. Reconnect to the same DISC and wait
for the original command to exit. Use the **same** trial path.

```sh
python3 -I -B tools/device/check_build.py inspect "$trial"
```

`inspect` checks the supervised service, helper, UI, decoder and binding
against the base install before and after a three-second idle observation.
It uses temporary probes and leaves builds, playback, trial files and the
receipt alone. `restored` stays false because inspection cannot verify cleanup.
**If `same_boot` is false, keep the backup and never apply the old receipt.**

On the original boot, after playback settles, finish an interrupted return
without replaying audio. A refusal calls for inspecting ownership and state.

```sh
python3 -I -B tools/device/check_build.py restore "$trial"
```

Recovery checks boot, file hashes, owner, bindings and playback. It refuses
to take over active playback and follows the mode in the receipt. On failure,
`restore_step` identifies the last check. `verify_ui` points to the binding
check. `release_native` means cleanup was
unconfirmed after verification. The private UI copy is deleted after a
confirmed return. Never commit the directory or attach it to a bug report.

### Compare completed trials offline

Create one private directory with `results=$(mktemp -d)` outside the checkout.
Give each run its own recovery path. Add `--series "$results"` to every run
and redirect stdout to distinct `before-*.json` or `after-*.json` files there.
Alternate builds to limit warm-up effects. Keep failures separate and count
them when assessing reliability.

The first prepared result pins the track even if playback fails. A different
query, row, duration, profiling or service-only mode fails before staging.
If Search changes the track ID, title, artist or duration, the runner skips
Select and attempts restoration. Keep the hidden salt and digests private.
Use a fresh directory for a different comparison.

```sh
python3 -I -B tools/device/compare_builds.py \
    --before "$results"/before-*.json --after "$results"/after-*.json
```

The comparator accepts distinct successful reports with verified idle,
playback and restoration, one build per group and a common duration.
It rejects mixed series and UI restart modes. Older reports imply a UI
restart. If all reports omit the series, `workload_verified` is false.
A verified workload covers the track and test settings. Device, network
and audio encoding still need to match.

### Read the metrics

Each metric gives count, minimum, median and maximum. The delta is the new
median minus the old one, or null if **any** run lacks that metric. Compare
like phases across repeated runs. Inspect a single report for an outlier.
Independent medians can describe different trials.

| Timing | Meaning |
| --- | --- |
| `start_ready_ms`, `resume_ready_ms` | Until observed playing, including polling. Start includes selection checks and excludes host Search. Resume begins at Resume. |
| `select_to_pcm_ms` | Selection to the first helper acknowledgement. Sound reaches the output separately. |
| `before_prepare_ms` | Includes `selection_stop_ms` for the previous track. The trial's final Stop is `stop_ms`. |
| `scratch_ms` | Wait for release of the previous temporary audio file. |
| `stream_ms` | Includes `resolve_ms` for storage resolution. Can overlap the key request. |
| `load_first_pcm_ms` | Sum of `load_decoded_ms` (prepared stream to first decoded packet, including helper startup) and `first_write_ms` (packet to acknowledgement, including `pacer_ms`). |
| `receiver_start_ms`, `receiver_resume_ms` | Receiver setup already included in playback readiness. Five cumulative checkpoints and a total become six intervals within each trial. |

Receiver intervals cover readiness and socket connection (`ready_connect`),
support (`options`), stream description (`announce`), transport (`setup`),
start (`record`) and initial volume (`volume`). For example, compare
`receiver_start_setup_ms` and `receiver_resume_setup_ms`. A full log tail,
flush, extra start or incomplete pair omits attribution. Missing is distinct
from a step below one millisecond.

Resource prefixes identify the candidate before Search (`idle_*`), after
Stop (`stopped_*`) and, with profiling, during playback (`start_*` and
`resume_*`). CPU is percent of one core averaged over the window. Deltas
are percentage points. RSS can include shared pages. RSS and available
RAM are recorded in KiB at the end of the window. The UI, service, helper
and system player are separate. Trial reports include the optional DACP
publisher only in quiet windows. Older reports may omit resources. Partial
samples are invalid.

### Locate a long packet gap

Sender totals require two windows covering the observed samples. With
unambiguous receiver sessions and packet details for both, inspect
`sender_start_*` and `sender_resume_*` separately.

- `max_gap_packet` is the one-based packet ending the first longest gap.
  If it equals `packets` and `padded_stop_gap_us` equals `max_gap_us`, the
  peak ends at Stop's padded packet. An earlier peak can tie the final
  interval. `gaps_over_100_ms` counts all intervals above the threshold.
- `keepalives` counts periodic OPTIONS requests. `max_keepalive_us` measures
  an exchange. Audio can continue throughout. `max_after_keepalive_us` is a
  gap ending at the first packet after a successful reply. The two maxima
  can come from different requests.
- Missing padding and post-reply intervals are omitted. OPTIONS metrics need
  an observed exchange. Older builds can make zero indistinguishable from
  absent counters. Ambiguous traces retain available totals.

## Interrupted transfers

`scripts/test-native-audio-mips.sh` runs offline. Add `--device` only on
an idle or stopped development DISC with the authenticated master. The
runner first checks QEMU and scratch isolation, then verifies free RAM,
tmpfs space and the streamed binary in a private directory under `/tmp`.
Every compiled interrupted-transfer case must pass exactly once in QEMU
and again on the DISC. Missing, substituted and duplicate passes fail.

Only these cases run on hardware. They use loopback HTTP to check byte
reassembly, repeated failures, invalid ranges, headers without data,
cancellation before and during data, early disconnects and seeks during
cooldown. No restart, account or playback is involved. The hardware limit
is 45 s. Record the hash and result. After SSH loss, check for a leftover
`/tmp/disc-fetch.*` stage before uploading more. Verify playback separately.

## Return from a RAM build

For a trial managed by `check_build.py`, use [its recovery command](#recover-an-interrupted-trial).
For a manual deployment, keep the original UI and its verified hash on
the development Mac. Stop playback before switching services. Use a fresh
label for each build.

- `run-native.sh` checks RAM binaries before retiring the old service. It
  can restart the installed service after a failed socket handoff once the
  candidate exits. Successive runs remember whether the first stopped the
  supervisor. Uploads use compression when both ends support it.
- Redeploy the UI after switching so its receiver guard uses the active
  helper. The tool checks owner, executable, inode, bindings, watcher and
  launch receipt. `reused=1` still restarts the UI, using the live executable
  and a RAM receipt. Existing userdata backups stay intact. A different
  binary is verified after transfer and swapped with a backup. Normal launch
  failure triggers a rollback attempt. Disconnection or power loss can leave
  the outcome uncertain.

For base firmware, restore using the **exact live label** in place of
`candidate1` and a fresh UI label in place of `restored1`. The UI alias
must target `/opt/diskos/bin`. A different owner, updater selection or
disabled installation blocks restoration. Rebind only after success.

```sh
tools/device/run-native.sh --restore candidate1 &&
    DISC_RUN=/tmp/disc-spotify-app tools/device/deploy-ui.sh restored1 "$ORIGINAL_UI"
```

Check running hashes, UI helper path, sign-in and idle playback. A helper
still referenced by the UI stays in RAM until reclamation or reboot.
Inspect actual processes and bindings before retrying a broken transfer.

## Single reads

With a staged collector, [catalog_status.py](catalog_status.py) takes
`--host`, `--control`, `--helper` and a fresh private `--output` directory.
The default reads STATUS. Use `--queue-status` for queue state or
`--completion` for cached terminal evidence. The helper checks the socket
and root peer, sends only those fixed v7 requests and writes to a pipe
within 750 ms. STATUS accepts up to 32,768 bytes, the other replies 8,192.
The host validates legacy and [current queue schemas](../../../native/CONTRACT-v8.md),
discards additive settings and saves only the sanitized observation.
