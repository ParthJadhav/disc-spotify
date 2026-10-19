# Native P2 implementation (2026-10-19)

The first sections record round 1 at `9739d88`. Round 2 corrections and final
validation are recorded at the end; they supersede the affected round-1 limits.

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

## Round 1 validation (9739d88)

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

## Round 2 independent-review corrections

Scope: fixes the six follow-up findings on `native-p2`; no device access, push,
merge, protocol additions, or UI source changes.

1. **Long seek/restore:** remove the per-seek 256-page / 4 MiB / 100,000-packet
   quotas counted from BOS. Legitimate replay is bounded by the pre-existing
   finite-source `StrictLimits`, with a generous 60-second cooperative wall-time
   guard checked between operations. A blocked source operation keeps its own
   existing timeout; this is not a hard I/O deadline. The actor acknowledgement
   timeout remains unchanged. The round-1 limit demonstrably broke ordinary long
   seeks/restores, superseding the round-1 claimed qualification above.
   Synthetic tests build 4- and 12-minute streams from actual encoded Vorbis
   pages: 156 kbps / 4,078-byte pages and 314 kbps / 4,554-byte pages. Both seek
   and fresh decoder request binding (the initial-position restore operation)
   reach 90%, and decoded samples follow the Vorbis overlap packet. Reader tests
   also drain the suffix and preserve the absence of continuous-prefix proof.
2. **Categorized Search:** raise the collected provider-body cap to 512 KiB;
   `CONTRACT-v8.md` now states that exception. This accommodates the recorded
   356 KB live reply without allocating a generic JSON Value tree in production:
   typed deserialization skips ignored fields, collects at most 512 KiB, and
   rejects a 21st category hit during deserialization, before allocation of a
   larger hit vector. A 100,000-empty-hit fixture checks this boundary. Total device RSS is not measured here.
   HTTP regression accepts a categorized reply with 360,000 bytes of ignored
   presentation data, and refuses 524,289 bytes before parsing.
3. **Dropped diagnostics / long lines:** the next successful atomic batch
   includes `disc_log_dropped_v1` with the accumulated count. A failed batch
   restores that count and includes its newly dropped line. Oversized lines keep
   the first 2,048 characters, also capped at a UTF-8 boundary within PIPE_BUF;
   ordinary lines and the report share one at-most-4,096-byte write.
4. **Supervisor pipe flags:** reopen `/proc/self/fd/N` with O_NONBLOCK and
   O_CLOEXEC to obtain a separate open file description for each write. Never
   apply F_SETFL to the shared stdout/stderr description. Pipe tests check flags
   before/after full, recovered and closed states; no blocking fallback is used.
5. **TCP keepalive:** retain the 30-second idle time and add a 5-second interval
   with three probes. Tests inspect all four actual Linux socket options.
6. **Trust-store recovery:** cache only successful connector construction.
   Failed builds leave the OnceLock empty; a subsequent attempt can retry.
   Tests cover failure, later success and reuse without another build.

### Round 2 validation

The independent diff review found category-allocation amplification after the
Search cap increase. The bounded `search_hits` deserializer addresses it; the
narrow follow-up review reported no remaining findings.

- Extra offline package tests (same existing Docker wrapper, locked/offline,
  `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=2`):
  `cargo test --offline --locked -p disc-resident-service -p librespot-core -p librespot-playback -p symphonia-format-ogg --features offline-native-catalog-test --lib -- --test-threads=1`:
  core 32 passed, playback 13 passed, Ogg 14 passed. The normal native script
  does not select these vendored package tests.
- `DISC_SKIP_FETCH=1 CARGO_BUILD_JOBS=2 scripts/build-native.sh`: exit 0;
  static MIPS32r2 hard-float ABI check passed. Artifact 10,859,648 bytes;
  SHA-256 `7f347463e9d0e7d4b85639dcdc098b66b9e54cafc21a959f569880fb22f2dc88`.
- `python3 -m unittest discover -s firmware/tests`: exit 0, 59 passed.
- `make -C ui/tests/spotify all OUT=/tmp/np2-ui2 -j8`: exit 0 with the existing
  isolated `build/np2-python` environment on PATH for Pillow; 432 scenes,
  341,903 geometry checks, 373 catalog parser checks. No UI source changes.
- `DISC_SKIP_FETCH=1 scripts/test-native.sh /Users/parthjadhav/Development/disc-spotify-wt-np2/build/native-tests`:
  exit 0; service 319 passed / 1 ignored, audio scratch 5 passed, trust 5 passed,
  helper bridge 30 passed, helper binary 26 passed, helper self-check 2,495
  checks, Python volume check and 4 control tests passed. Final host testing ran
  without concurrent rebuilds of its output directory.
- `git diff --check` and staged whitespace check: passed.

Development failures were confined to fixture setup/expectations: missing
fixture trait imports, the first Vorbis overlap packet having no samples,
Failure lacking Debug for unwrap, the HTTP script's old 256 KiB reply cap,
and a scripted metadata request left unconsumed until opening the search
category. The HTTP test-only reply ceiling is now 1 MiB (aggregate still 2 MiB),
allowing the 512 KiB-plus-one refusal test. Early full native runs with known
fixture failures were stopped before rebuilding their self-spawning executable;
their logs remain in ignored build output. Focused HTTP success/refusal tests
both passed before restarting final validation.

No physical-device latency, RSS, live Search, or partial-download wait behavior
was measured. The in-memory long-track tests prove seek and initial-position
binding/decoding, not hardware Wi-Fi resume. The cooperative wall-time deadline
cannot interrupt an in-progress source read.
