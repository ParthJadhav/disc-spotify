# Native P2 implementation (2026-10-19)

Scope: `native-p2`, no device access or protocol additions. Default v7/v8 reply
shapes and opt-in diagnostics remain unchanged. Existing P0/P1, P2-1, P2-11,
HTTPS 5-second connect timeout and two 429 retries were verified before editing.

- P2-2: existing epoch monitor samples the existing route/operstate decision
  only with an active session; three continuous seconds down shuts down the AP
  and enters the existing playback/session recovery handoff. No new timer.
- P2-3: a process-owned TLS connector caches the pinned roots and clones its
  handle across attempts. HTTP enables TCP keepalive after 30 seconds, retains
  at most one idle connection per origin, and expires it after 30 seconds.
- P2-4: one catalog window has a 30-second total deadline and at most 64
  fetch/hydration operations (queue keeps its stricter four-operation limit).
  Root replay keeps the last eight checkpoints before the target. Navigation
  beyond that replay allowance fails locally; forward browsing remains uncapped.
- P2-5: both device-code paths share polling policy. Transport errors, request
  timeouts, 429, 5xx and transient OAuth server errors retry with exponential
  delay capped at 30 seconds, respecting the advertised poll interval. Eight
  consecutive failures, 240 polls or the original authorization deadline end
  the attempt. Pending/slow-down responses reset the consecutive-error budget;
  terminal OAuth refusal/expiry still ends immediately.
- P2-6: seek and initial position restore share a replay budget of 4 MiB,
  256 verified pages, 100,000 acquired packets and five seconds checked between
  source operations. One page/read-ahead may cross the byte threshold; an
  in-progress spool read retains its existing download timeout. The actor's
  ten-second acknowledgement bound remains. Exhaustion never fabricates Seeked,
  continuous-prefix evidence or successful completion.
- P2-7: RNG startup admission retries for at most 60 seconds with backoff from
  20 to 250 ms, retaining signal cancellation and fail-closed syscall handling.
- P2-8: categorized search response collection is capped at 65,536 bytes,
  including ignored provider fields.
- P2-9: service and active vendored diagnostic paths use one bounded, raw,
  non-blocking write. Lines over 4,096 bytes, EPIPE, full pipes and write/setup
  failures increment a 32-bit drop counter rather than panic or wait. Logs are
  best effort; catalog socket responses do not use this logger.
- P2-10: artist tracks/albums retain the first 256 entities (albums deduplicate),
  with a separate 256 KiB ARTIST_V4 envelope/decode cap and unchanged identity
  validation. Response envelopes still use the existing bounded 20-row windows.
- P2-12: stale or missing catalog results emit fixed-field `disc_invariant_v1`
  and are discarded. Current failed work settles into existing local errors;
  newer fenced state, credentials and playback ownership survive. Unexpected
  queued work at Stop/Logout is discarded and diagnosed instead of returning a
  process-fatal error.

## Deferred

A verified Ogg page index/bisection is deferred. The strict reader's Vorbis
mapper retains headers, partial packets and overlap state; starting at a page
with only its granule/offset cannot safely reconstruct that state or establish
source-span evidence. This patch bounds the existing replay rather than adding
an unqualified random-page decoder path. Long cold seeks/restores can therefore
fail at the new limit. The five-second check is cooperative, not a hard deadline
for a blocking source read. Hardware latency/RSS and live provider compatibility
remain unverified by design.

## Validation

Regression coverage includes dormant/up debounce with a retained default route,
TLS store reuse, actual TCP SO_KEEPALIVE and pooled HTTP connection reuse,
Previous request accounting/checkpoint retention and total deadline, transient
pairing sequences/retry exhaustion/terminal errors, actual strict Ogg budget
refusal and negative evidence, delayed RNG readiness, 65,537-byte HTTP search
refusal, full/closed log pipes, 300-album HTTP metadata truncation above 64 KiB,
and contained result failures followed by another successful actor request.

The repository-required independent diff review found no correctness findings;
it called out the documented cooperative-seek and deep-Previous limits.
Final checks (all exit 0):

- `DISC_SKIP_FETCH=1 scripts/test-native.sh /Users/parthjadhav/Development/disc-spotify-wt-np2/build/native-tests`
  in Docker context `colima-disc-browser`: service 317 passed / 1 ignored,
  audio scratch 5 passed, trust 4 passed, helper bridge 30 and binary 26 passed,
  helper self-check 2,495 checks, Python volume check and 4 control tests passed.
- Additional offline Docker package tests, with the same target directory,
  cached dependencies and debug-info-disabled settings:
  `cargo test --offline --locked -p disc-resident-service -p librespot-core -p symphonia-format-ogg --features offline-native-catalog-test --lib -- --test-threads=1`:
  core 32 passed; Ogg 13 passed. These package tests are not selected by the
  normal native script.
- `DISC_SKIP_FETCH=1 CARGO_BUILD_JOBS=2 scripts/build-native.sh`: static,
  stripped MIPS32r2 hard-float ABI check passed. Artifact 10,859,648 bytes;
  SHA-256 `4c7210e8a927512a5f9b4204a9614c9e07c6c7ca87c60581afc3479196a05bc2`.
- `python3 -m unittest discover -s firmware/tests`: 59 passed.
- `make -C ui/tests/spotify all OUT=/tmp/np2-ui -j8`: passed using the isolated
  `build/np2-python` environment for its Pillow dependency. 432 scenes and
  341,903 geometry checks; 373 catalog parser checks; all 14 native default
  diagnostic fixtures and default/opted-in authentication fixtures accepted
  with their existing parser rules. No UI source changes.
- `git diff --check`: passed.

Final host tests ran without concurrent rebuilds of their output directory.
Earlier development failures were retained in ignored build logs: the artist
mock initially omitted downstream album hydration requests; parallel rebuilds
replaced a running self-spawning test executable. The independent vendored Ogg
run also exposed an old fixture include path and Packet `Debug` assertions;
those harness issues were corrected before the passing run. UI output was
cleaned before the final run because its fixtures require fresh directories.
