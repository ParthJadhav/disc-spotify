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

## Opening and returning to library pages

A navigation request stages a new browser until its provider responses are
accepted. It shares immutable checkpoints and category rows with the visible
browser. The new request owns the history order, the cursor it drains and
the rows it hydrates. Back still restores the previous window without a fetch.
A failed load cannot consume that window's pending albums.

An allocation probe compared `713fa5d` with this change using the MIPS32r2
release build under QEMU. Each row gives the mean per action or round trip
across 40 repetitions. A counting allocator wrapped the system allocator
only in the probe. It counted calls and requested bytes while preparing
and dropping the staged browser, excluding fixture setup, provider requests,
hydration, serialization and rendering.

| Action | Calls before | Calls after | Bytes before | Bytes after |
|---|---:|---:|---:|---:|
| Albums page 61, Next | 1,499 | 99 | 186,012 | 8,170 |
| Albums page 61, Previous | 1,465 | 97 | 175,081 | 7,618 |
| Albums page 61, Open and Back | 2,938 | 203 | 352,254 | 17,248 |
| Artist, open Albums and Back | 3,612 | 23 | 237,762 | 2,466 |
| Artist's albums, Next | 1,868 | 74 | 121,751 | 3,939 |

The synthetic library used 50 albums per provider response and 20 visible
per page, leaving 30 pending on page 61. The artist had 256 tracks and
256 albums. The probe measured allocation traffic alone. Device latency
and peak memory still require hardware measurements.

Run the `navigation_shares` and `album_navigation_reuses` tests in the
native host suite for storage sharing, divergent retries and a provider
cursor cycle followed by Previous and two successful Next requests.

## Searching a cached collection

Album and playlist queries used to copy up to 500 rows before matching.
Now they share an ordered scan, as Liked Songs does. Each query retains
up to 200 matching positions and builds a page of up to 20 rows. A single
buffer handles ASCII case folding for titles, artists and playlist owners.
An empty result drops its reference immediately. The worker checks the
ten-minute cache lifetime on its existing idle wake and before reuse.
A nonempty result can keep the full scan alive after expiry so Next, Back
and active Liked queues still work.

The following measurements come from a separate MIPS32r2 release probe
under QEMU with one CPU and 128 MiB. It counted allocation requests and
the sum of requested bytes per cached query against `49f9ff4`. Each case
ran 40 times. The probe cloned a cached frame and a synthetic 20-row Back
page with no pending entries, then ran `matched_browser` and dropped its
result. The inputs had 500 albums or playlists, or 2,000 liked tracks.
The full-page case matched every title. Albums and playlists produced
the same counts.

| Collection and query | Calls before | Calls after | Bytes before | Bytes after |
| --- | ---: | ---: | ---: | ---: |
| Albums or playlists, no match | 2,569 | 70 | 113,059 | 4,207 |
| Albums or playlists, full page | 1,830 | 137 | 100,899 | 9,759 |
| Liked Songs, no match | 4,068 | 70 | 86,059 | 4,207 |
| Liked Songs, full page | 336 | 137 | 14,431 | 9,759 |

These numbers exclude the initial provider scan, a pending Back cursor,
IPC and rendering. They measure allocation traffic. They cannot establish
peak RAM or a device speedup. The offline HTTP tests cover a folder gap
where the Back cursor has 19 pending playlists. The filter can match owner
names while the unfiltered pages leave the artist field empty.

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

### Native cost of serving a cached cover

A cover request used to build and discard the entire visible artwork manifest
for every 3,072-byte chunk. Each request still refreshes the playback binding
and removes hidden handles. Only a manifest response creates handles. The
native service now releases the player lock before encoding a shared slice of
the cached cover, then drops that slice before waiting on the socket.

| Per 96 KiB cover, MIPS32r2 under QEMU | Before (1567cb4) | After |
|---|---:|---:|
| Heap allocations | 6,625 | 417 |
| Total requested heap bytes | 1,406,368 | 320,928 |
| Median processing time | 8.407 ms | 3.537 ms |

A temporary counting allocator wrapped the Rust system allocator in both
release probes. Each ran on one virtual CPU with a 128 MiB limit. The probe
served the twentieth of 20 distinct tracks with a context cover also visible.
It parsed each of 32 prebuilt v7 requests, ran the real actor reply path and
serialized the response. One warmup batch preceded five timed batches of
12 covers. Times include emulator overhead. The allocation figures measure
traffic across each transfer. Peak memory, network and socket latency, image
decoding and display time need separate measurements.

The native tests `full_cover_replies_share_bytes` and
`chunk_reads_only_use_advertised_handles` check both protocol versions,
shared chunk storage, response limits and revocation during a transfer.

## Cached radio transitions

While a new track loads, the actor keeps the current queue and a recovery
snapshot. These copies now share track IDs, unchanged metadata and pending
radio pages. Advancing the radio cursor still gives the worker a private
copy before it consumes a page. Each track occurrence travels with its
original position so switching shuffle off can restore the remaining order,
including repeated tracks. Selecting a song from Search copies just the seed.

A counting allocator in a temporary MIPS32r2 release build compared
`85ea64e` with the change under QEMU, one CPU and 128 MiB. The table gives
the mean calls and requested bytes per operation over 200 repetitions after
one warm-up. Each operation starts with 32 history entries, the current
track and 19 upcoming tracks. The radio cursor has another 236 tracks.
Each cached row has a 96-byte title and a 64-byte artist.

| Operation | Allocations before | After | Bytes before | After |
|---|---:|---:|---:|---:|
| Take a radio provider snapshot | 239 | 0 | 11,404 | 0 |
| Copy the queue model | 54 | 1 | 2,912 | 832 |
| Evict one history entry from shared metadata | 158 | 2 | 14,788 | 228 |
| Turn shuffle on and off | 106 | 0 | 4,656 | 0 |
| Stage a cached Next with a recovery copy | 748 | 8 | 43,652 | 2,124 |

The last row includes two queue model and provider snapshots, reservation,
recovery positioning, copying the target ID and row, committing the new
position and pruning metadata. It excludes initial storage, filling a new
page, provider requests, audio, rendering and the rest of the actor. Shared
rows and track IDs add reference counts and allocations when first stored.
These measurements do not predict peak RAM or time to audible playback.

The native suite checks the exact shuffle order, duplicate removal, divergent
radio cursors, eviction with an older snapshot still alive, and recovery at
track boundaries. Run the tests matching `queue_` in the host build described
above, or run `scripts/test-native.sh` for the full suite.

## Preparing status replies on the DISC

The UI polls while the current page usually stays the same. The native
service now holds a shared reference to the published track list and library
view while preparing each response. Navigation can replace the page while an
earlier reply is being serialized. That reply still has its original rows.

On 27 December 2026 the same DISC ran three batches per build. Each batch
parsed and encoded 5,000 v8 STATUS requests for each synthetic page. These
are median times per request. Both builds returned the same byte counts.

| Page | Previous (µs) | Shared (µs) | Response bytes |
|---|---:|---:|---:|
| Empty | 55.9 | 54.3 | 592 |
| 20 tracks | 258.6 | 166.3 | 2,661 |
| 20 albums | 238.6 | 158.9 | 2,173 |

The test includes parsing the request, taking a snapshot and serializing
the reply. It excludes socket I/O, live artwork, rendering and network time.
The extra reference count and page allocation happen when publishing a page.
The test executables were `0dcf739e` and `c42a95c4` respectively, both built
for release with the hard-float MIPS SDK. The test filter is
`enrollment::performance_tests::status_poll_cost` with
`--exact --ignored --nocapture`. On the host, use the service test build
from `scripts/test-native.sh`. Timing varies by architecture and build mode.
