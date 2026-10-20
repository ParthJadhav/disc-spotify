# Track preparation and scratch fallback (#50)

The current preflight started the audio-key request and audio-file opening together.
If Spotify refused the key, dropping the opened file cancelled its fetch, but the
fetch writer could keep its RAM reservation until it observed cancellation. The
next bitrate's immediate admission check could then refuse an otherwise playable
track. This was still present after PR #67.

## Changes

- Acquire the key before starting the file fetch. Rejected keys allocate no spool.
  The shared candidate helper is used by production and the regression fixtures.
- Keep key and file errors distinct. Key refusals can select another asset; exact
  file-size/RAM refusals can select a smaller asset. Other file errors stop with
  `audio_file`, preserving their error kind rather than emitting a key diagnostic.
- Store the file identity inside `PreparedSpool`. Transfer only to the matching
  file; mismatches and missing files fail without transferring ownership, so Drop
  cancels the fetch.
- Add `stage: advisory` or `stage: exact` to scratch-refusal events. No private
  strings, paths, URLs or account identifiers are added.

The existing 30-second overall preparation bound, key retry policy, cancellation
handling, 160/96/320 preference order and RAM limits are unchanged. Key and CDN
setup now run serially, so startup may take longer than the old overlapping path.
This change does not alter PCM pacing, audio quality or the audio bridge.

## Validation

The negative control used the shared helper with the old concurrent ordering.
The new fallback and no-open-on-key-error regressions both failed; the other
16 preparation tests passed. The fallback fixture uses a 12-minute track and a
modeled fetch writer retaining its reservation. It does not run a real CDN fetch.

Additional checks cover file-error classification without advancing to another
asset, cancellation while waiting for a key, exact scratch refusal, and matching,
mismatching and missing prepared-file transfers.

Independent source review found no remaining correctness issue. The offline
host run passed 331 service tests and 14 playback tests, with one existing service
test ignored and no failures. The run used both packages with
`--features offline-native-catalog-test -- --test-threads=1`.

The MIPS build passed its static MIPS32r2 hard-float ABI check. Binary SHA-256:
`acc5a3386da57b87c037cbdd8d6a6bdd6530a1f2e22a6d19565945da84c8e927`.
No physical-device playback qualification is implied. The saved SSH control
connection was unavailable during this work; no firmware was flashed.
