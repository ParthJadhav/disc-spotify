# Browsing and artwork on a 128 MiB DISC

These measurements use synthetic data on the host. They isolate the cost of
copying navigation state and preparing a cover. They do not measure network
latency, decoder memory, battery life or the time from a tap to audible playback.

## Paging

A queue snapshot used to copy the entire navigation history and then discard
it. The queue now shares the immutable cursor and starts with empty history.
Each browser keeps its own position. Advancing a cursor copies the working
position, shares validated pages and keeps at most 256 recent track IDs as
fixed-size bytes. The regression test advances the queue and browser separately,
then goes back in the browser and checks that the original first track returns.

| Median over five batches of 1,000 snapshots | Before | After |
|---|---:|---:|
| Queue, excluding browser history | 58.022 ms | 0.114 ms |
| Browser, retaining eight checkpoints | 57.337 ms | 0.151 ms |

Both binaries ran in the same Linux ARM64 container with the same test at
offset 500 of 600 tracks and a full duplicate window. To reproduce, run the
following from the native workspace in the Rust build environment. For the
baseline at `28b8218`, copy only the ignored benchmark into `replay_bound_tests`.
The timings include creating and dropping each snapshot.

```sh
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 \
cargo test --offline --locked -p disc-resident-service \
  --features offline-native-catalog-test \
  --config 'profile.test.package.disc-resident-service.opt-level=2' \
  deep_pager_snapshot_cost -- --ignored --nocapture --test-threads=1
```

Filter scans can receive a new continuation link on every empty page. The
30-second deadline still applies. A Liked Songs scan also stops at 192 fetches
including metadata. Albums and playlists stop at 64, with up to eight separate
optional owner lookups. Exhaustion returns `library_limit` and the unfinished
scan stays out of the cache. Unusually sparse libraries can hit this limit
before reaching the item cap.

## Artwork

| Worker test | Before | After |
|---|---:|---:|
| Peak heap for a 360 px cover from 96 KiB | 875,958 B | 388,800 B |
| Peak heap for a 42 px thumbnail | 17,722 B | 7,000 B |
| Three socket replies delayed 40 ms each | 54 sleeps | 3 readiness waits |
| Three pending intervals of 200 ms | 66 sleeps | 3 interruptible waits |

Run `make -C ui/tests/spotify all OUT="$PWD/build/ui-$(date +%s)" -j8`
from the repository root. The worker test counts wrapper calls and live
worker allocations. The baseline uses the same instrumentation against the
old worker. Sleep counts vary with scheduling. A newer request or cancellation
wakes the pending interval. An in-flight request can still take up to 1.5 s
to finish so the worker can cancel the right transfer.

The pixel checks cover padded rows at 42 px, a 148 px cover and the full
360 px cover. The physically circular 360×360 display requires at least
8 px touch clearance, 6 px text clearance and 36 px targets. Across 522 scenes
the measured minima were 8.0 px, 8.5 px and 36 px respectively.

For device qualification, follow the [cold boot procedure](startup-readiness.md#hardware-procedure-for-the-coordinating-owner).
Also measure peak UI and decoder memory together with tmpfs use, rapid
scrolling and repeated track skips on the same device and firmware base.
