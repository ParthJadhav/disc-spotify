# Terminal failure spin and restored playback

Branch `fix-spin`, based on `4703112c593f48302cbd6c39fb2d4cb6771eeba2`.
No device access, deployment, flashing, credentials, or UI changes.

## Failure mechanism

`startup::run` builds a Tokio **current-thread** runtime and calls
`block_on(dispatch())` on the process main thread. `run_epoch` polls its worker
future inline in that runtime; the catalog accept loop shares the same future.
The separate librespot Player thread creates its own runtime. Idle Tokio worker
threads therefore cannot rescue a main-thread worker that never returns Pending.

Both new natural-advance paths call `queue_actor::natural`, which calls
`State::refresh`. A failed resident playback snapshot calls `latch_failure`.
Previously every call incremented the output interruption epoch, notified its
condition variable, and published the playback watch, even if failure was
already latched. The watch arm became ready during its own predicate check.
Refreshing after the wake published another wake. This repeated inside a single
poll, starving the catalog listener and Tokio timers on the main runtime.

The fix independently records whether the failure interruption was published.
This is deliberately separate from `model.failed`: callbacks and sink snapshots
can set failure before `latch_failure` first runs. The first latch must still
interrupt output and notify; subsequent observations must be inert.

## Restored terminal and artwork

Diagnostic terminal code **1 means DecoderExhausted**, not helper exit status 1.
The diagnostic precedes completion qualification. Helper state 4 followed by
state 1 is also the normal STOPPED-to-LISTENING cycle in the same helper
process; those reports alone do not prove a process restart. A nonzero initial position
uses strict decoder seek binding, which cannot claim continuous-prefix decoding.
Previously only a subsequent explicit Seek command enabled suffix-exhaustion
qualification, in both Player and the resident adapter. A restored track could
therefore reach decoder EOF and then be classified as a read failure, disarming
its queue and triggering the self-wake bug above.

Player now records successful initial seek binding for that exact play request,
including rounding to zero. The resident adapter accepts the existing strict
suffix witness for an initial position as well as an acknowledged explicit seek.
Source-span/EOF, EOS, drained packet queue, generation binding, positive PCM and
remote helper STOP acknowledgement remain mandatory. Failed binds and malformed
or truncated encoded data retain their failure paths; this does not claim codec
integrity or continuous-prefix decoding after a seek.

The replacement epoch resets the artwork engine. Successful restore now re-arms
art from the saved queue owner's current row against the old playback generation,
so the manifest binds it to the new playback generation. It does not depend on
browser rows, which a repeated search can replace. The saved membership value is
already carried in that queue owner; the regression checks it remains true.
The supplied stderr/stdout do not record queue membership or UI capability state,
so the observed missing heart cannot independently be attributed to artwork.
No membership value is invented when its original lookup was unknown.

Categorized search selections seed the existing radio queue from the selected
track; they do not play the category's visible result list sequentially. The
regression exercises this radio context and verifies exactly one next ticket
at restored EOF. Real recommendation retrieval and receiver audio remain device
qualification work.

## Native-perf-1 loop audit

Compared `d46fae7^1..d46fae7`, including its review fixes.

- Enrollment `during` and idle worker: failure notifications made idempotent;
  both watch waits now retire a closed receiver and retain their one-second
  fallback. Request-line EOF already returns UnexpectedEof. Control/job closure
  exits the owner; cancellation watchers return on closure. `run_epoch` awaits
  its interval, guards empty JoinSets, and exits when its worker completes.
- Resident `wait_for` and seek: watch closure returns failure. Player events are
  finite external events; repeated status observations no longer publish events.
- Managed helper drain: zero-byte reads already set EOF and break; activity
  excludes EOF pipes. Added a retired-helper EOF regression. A failed AsyncFd
  registration now waits for the bounded audit instead of repeatedly completing;
  closed SIGCHLD streams are disabled in supervision and shutdown. Reap, force
  deadlines and pipe grace remain intact.
- Scratch inotify drain: zero-byte reads now disable the watcher, just like other
  errors, preserving its 75 ms fallback and one-second admission grace.
- Native audio transport: EOF/zero writes fail, retries check a fixed deadline,
  and cancellation interrupts the exact borrowed socket. Pacing loops wait on
  the condition variable until their predicate/deadline changes; EOS padding has
  a finite frame budget.
- Helper DACP publisher: stdout EOF/HUP previously could remain permanently
  readable while the process was still alive (also after its one-byte readiness
  marker). The monitor now keeps consuming lifecycle output, treats EOF or extra
  bytes as failure, removes and joins the child, then applies existing backoff.
  Added a live-child closed-stdout regression before and after readiness.
- Helper bridge/control: TCP EOF/errors fail; timing UDP drain is limited to
  eight datagrams per wake; framed I/O has fixed deadlines/step limits; signal
  wakeups terminate through cancellation. Idle accept renews only its audit
  window. Publisher D-Bus processing returns errors on disconnection.
- Artwork completed JoinHandles are taken before polling, never repeatedly
  polled after completion. Eviction either removes an entry or returns an error.
  Discovery visitors consume bounded input; library paging/filter scans retain
  cursor/scan limits and await network work; owner batches join four finite
  operations. The remaining performance changes add no waiting loops.

## Validation and symbol custody

Build/test logs and symbol artifacts live under this worktree's ignored `build/`.
The ordinary baseline build reproduced the observed native exactly:

```
dd06c9f687b50ff0ae1cc3aee4e17f8f83bf7eccde87aaa40ddf2880fb25326d
```

A separate Cargo `strip=none` build changed `.text` and was **rejected** for PC
mapping. Symbol custody and final test/build results are recorded below after
verification. Host fixtures and MIPS builds do not establish device CPU, Wi-Fi,
DAC output, or receiver recovery behavior.

The capture uses the original Cargo profile (`strip=true`) and original Rust
objects. An isolated SDK linker wrapper runs the original link, saves its
stripped output, relinks those same objects without `--strip-all` for symbols,
then restores the original stripped output. Neither target JSON nor Rust flags
are changed. The wrapper, exact linker arguments and map are in
`build/baseline-capture/`; its stripped output again hashes to `dd06c9f6...`.
LLVM 19 `llvm-objcopy --dump-section .text=...` followed by `cmp` confirms the
symbol-bearing capture has identical `.text` bytes:

```
.text SHA256: 5c5ee9b344e46690e3c26c8a080e6c75f01e2b90e9a543acb057e8582d1f15a3
unstripped SHA256: 904dcc3083e917e64219f21a1b25b57481f0a006e03f6e8bfecdfdee29168db2
```

`llvm-addr2line -a -C -f -i -e captured.unstripped` in the build container gives:

- `0x00BEAEE4` (13 samples): `__clock_gettime64`.
- `0x00BDACF0` (5): `syscall`.
- `0x009374FC`: `tokio::runtime::handle::Handle::try_current`.
- `0x008BF718`: `std::time::Instant::checked_add`.
- `0x006D5010`: `core::ptr::drop_in_place<tokio::time::sleep::Sleep>`.
- `0x0059AABC`: `std::sys::sync::mutex::futex::Mutex::unlock`.
- `0x004A9A04`: `enrollment::worker_cycle::{closure#0}::{closure#2}`.
- `0x00424304`: `core::ptr::drop_in_place<Option<String>>`.
- `0x00BF7724`: `__floatuntidf`.

All PCs are direct virtual addresses: the saved maps show a static non-PIE
mapping at `00400000-00dcf000`; no ASLR offset is applied. These are sampled
instruction locations, not captured call stacks. The release profile has no
Rust DWARF, so this exact capture establishes function ownership but cannot
recover inline callers. A separate line-table build also changed `.text` and was rejected for inline
PC mapping. No inline stacks are claimed. The worker closure and repeated clock,
timer construction/destruction and locking locations agree with the source-level
self-wake mechanism; the regression supplies the causal host check.


## Host regression results

The final native service run passed **253 tests**, zero failed, one ignored
host microbenchmark (`build/native-tests/tests.log`). In an isolated copy of
these sources, reverting the failure-publication guard makes the new test fail
at the assertion that repeated queue refreshes produce no watch notification.
Reverting initial-position seek qualification makes the restored-search test
observe `read_failure` instead of `decoder_exhausted`. These controlled mutations
used the same Linux capability-free host guard as `test-native.sh`; logs are
`build/mutation-tests/failure-latch.log` and `restore-eof.log`.

The restored-search fixture uses genuine encoded Ogg, a synthetic DSCP peer and
positive STOP acknowledgement. It checks a suffix witness without claiming
continuous-prefix decoding, saved artwork after browser rows are cleared, known
membership, and a single natural next-ticket reservation. Separate tests check
closed watches and retired helper pipe EOF on a current-thread runtime.

Final hard-float artifacts (static MIPS32r2 o32 FP64 NaN2008, ABI checks passed):

```
2be265a51d4375f8c87e2fedeed21edcfb02adea439fcae9581558752ac39404  build/native/disc-resident-service
1022fe9e5f56d8e96a508653fe6096376606c98c410e21f1a860517c1a84b35f  build/helper/disc-audio
```

Commands use Docker context `colima-disc-browser`, `CARGO_BUILD_JOBS=2`, default
`DISC_FLOAT=hard`, and absolute output directories under this worktree:
`scripts/test-native.sh`, `scripts/build-native.sh`, `scripts/build-helper.sh`.

The complete `scripts/test-native.sh` run passed: scratch tests (five, including
its subprocess check), trust tests (three), helper suites (30 and 26), helper
self-check (2495 checks), and the volume Python/Rust checks (four Rust tests).
There were no failed tests. Existing build warnings remain. `git diff --check`
passed and `git diff --name-only -- ui/` was empty.
