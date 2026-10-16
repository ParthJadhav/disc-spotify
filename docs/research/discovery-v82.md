# Discovery UI v8.2 qualification

Updated 16 October 2026. Draft PR: [#34](https://github.com/ParthJadhav/disc-spotify/pull/34).

## Implemented

- Categorized Search: Top tracks, Artists, Albums and Playlists; artist pages,
  nested Back and existing album/playlist Play and Shuffle actions.
- Recently played on Home, explicitly limited to songs played on this DISC
  during the native service's current session. This is not Spotify-wide history.
- These routes appear only when native INFO advertises them. Older natives keep
  the three-tile Home and track-only Search.
- A library window is associated with the UI's admitted root request, query and
  native instance. Failed/refused Search cannot show saved Albums, and vice versa.
  Retry repeats the correct root. The legacy search also checks its query.
- Loading/error messages after page changes return to the visible top of the list.
  Search, Previous and Recently played use context-specific wording.

## Completed checks

Native source `45aca9c` is unchanged by the UI commits. Existing host evidence in
the `disc-spotify-v82` checkout records 183 service tests, three trust tests,
2,493 helper self-checks, four volume tests and 17 DACP tests passing. Its MIPS
native build is `4d1694c94c7f15364db156d9419c3c4779b8757ec73facec98cbd57234c7aa05`.
Reuse these results while the native sources and build inputs remain unchanged.

UI source `679d38b`: all nine host targets pass. Geometry covers 261 scenes and
144,613 checks with zero failures. The new ownership regressions fail against the
previous `d0e0afa` implementation. The UI owner inspected the rendered frames.
These are circular-layout and synthetic interaction checks, not device evidence.

Root rebuilt the MIPS UI from `679d38b` with `scripts/build-ui.sh`:

- `mq_ui`: `ff6287c60cdb1b7916237b94170226a9a8d6962b75d50bb73d0310cde5998bf5`
- `diskos-artdec`: `85afaebfaed1924ae8014bbc25b7b0195994b4283158c4e81689177cdec245b0`

Build logs are in ignored `build/ui/build.log` and `build/ui/artdec.log`.
GitHub Actions cannot start because of the account billing/spending-limit
restriction; local passes do not replace required repository checks.

## Remaining device checks

The new discovery routes and repaired UI have not run on the DISC. Check live
categorized searches, artist navigation, nested paging/Back, empty/error/retry,
Recent after playback and a native restart, and legacy-native fallback. Obtain
screenshots on the physical 360×360 circular display.

Window ownership assumes this UI is the sole client changing the native library
browser. A lost root-command reply does not adopt an uncertain window; the UI
re-asks once. A screen starting against an already-populated native browser also
asks for its root instead of adopting the old window.

Keep this deployment separate from the audio-stutter comparison in PR #35 so a
playback change can be attributed to its native candidate. SSH currently refuses
connections; check the boot and running binary identities when access returns.
