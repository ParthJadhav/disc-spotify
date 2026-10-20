# Incremental player updates and inline errors (UI)

Status: host-tested candidate with partial device validation on 20 October;
see [DEVICE-LOG.md](../DEVICE-LOG.md). The display is **PHYSICALLY CIRCULAR
360x360, NOT SQUARE**: targets must be ≥36 px, ≥8 px from the glass edge,
and text ≥6 px from it. Review of the flavor harness found that the shared
geometry test measured horizontal chord clearance rather than radial clearance.
The historical clearance results below therefore do not prove those margins.
The [radial-clearance repair](radial-clearance.md) corrects the metric, including
extended hit areas, and moves affected controls inward. Its shared suite passes
513 scenes / 405,476 checks plus sanitizers. Those new layouts have not yet been
installed on the device.

## What the user saw

- **A track change rebuilt the screen.** Native sets `state.busy` and `load_queued` for every load: Select,
  next/previous, and the queue's own advance at the end of a song (`queue_actor.rs`). The catalog rows and their
  generation do not change during a load (CONTRACT-v8, Select). The UI cleared the page on *any* busy (`tick()` →
  `clear_page()`). As a result:
  - the list blanked and came back scrolled to the top;
  - every row dimmed and then undimmed;
  - in Full circle, Now Playing flipped to the square layout, with a placeholder cover, a grey ring and the title fades,
    then flipped back;
  - the ring hid and re-showed. Because the ring wraps the whole glass, each hide or show repaints all of it;
  - "Loading track..." or "Skipping..." replaced the artist line, and the transport, shuffle and repeat buttons dimmed;
  - the stock Home card went through "Spotify" / "Track ended" / a play glyph before the new song.
- **Spotify errors popped up over the firmware Home.** `ui_toast` from Spotify code reached the stock toast whenever
  SpotiDisc was hidden. This covered Home transport refusals, refused controls, cancelled switches, "Skipped an
  unavailable song", and "SpotiDisc didn't answer".

## What changed (ui/ only)

| Where | Change |
|---|---|
| `spotify_catalog.c` `catalog_busy()`; `commands.c` `tick()` | The page is cleared only for a busy that replaces the catalog (searching, library_loading, signing_out, recovering, restoring, reconnecting). A playback busy keeps the window laid out. |
| `render.c` `track_hold()` / `native_advance()` | One hold per render. `holding` (Now Playing, the pill, both Home cards): the last named song stays until native names the next one, but never while reconnecting, so the cards then say what native says, with native's own glyph and buttons. `np_hold` (Now Playing's title only): also while reconnecting. Native's own advance is quiet for 2.5 s, then says "Loading track...". The user's own step says "Skipping..." or "Going back..."; the user's own Select (`now_known`) is never treated as native's advance, so it says "Loading track..." at once. |
| `render.c` `render_playing()`, `artwork.c` `art_kept` | Full circle keeps its layout across a change. The last song's 360 px decode stays on the glass while the last song's name does. Once the next song is named, its name waits up to `ART_HOLD_MS` (1.5 s) for its own decode, so name and art change together in one repaint. After that bound the new name shows over a black glass (never the old art under the new name), and the square cover comes back after the existing `CIRCLE_WAIT_MS`. The kept entry is the cache's own: it is exempt from pruning only while shown and only for the same instance and epoch, and `art_free` releases it. |
| `render.c` `render_progress()` | Between songs the ring is never hidden. It stays where the last song ended while that song's name shows, then empties once (`ring_frozen`, no position claimed, not clickable, time hidden) in the frame the new name arrives. |
| `render.c` `render_playing()`; `commands.c` `playback_control()` / `queue_control()` | Between songs (`np_between`: held name, the art wait, or native's advance; not a reconnect) the controls keep their look. A tap native cannot take yet answers "Wait for the track to start" as SpotiDisc's toast, with no render. The user's own Next or Previous dims its button at the tap, as before. |
| `render.c` `track_wait()`; `commands.c` `row_tap()` | List rows and page buttons keep their look while a track loads. A tap then answers "Wait for the track to start". |
| `ownership.c` `publish_home()` | The stock Home card is written once per song, never with generic words or a paused glyph in between. While reconnecting it shows native's words and glyph. |
| `spotify_catalog.c` `sp_say()` / `sp_answer()` / `sp_reply()` / `notice_live()` | On the glass, errors use Spotify's own toast, as before. While SpotiDisc is hidden there is no popup. A reply to a command sent while hidden (Home's, Quick Settings' or the sleep timer's transport) goes through `sp_answer`: nothing pops up and nothing is kept. Other hidden failures, and "Skipped an unavailable song", wait up to 60 s. They then show for 6 s in secondary grey, in place of the artist on Now Playing or SpotiDisc Home's card (which scrolls if the words are too wide), and only while a song plays and that line has nothing of its own to say. A live failure, load, skip or the gap between songs wins, and the notice keeps waiting without its time starting. The list never shows a notice, because a note there pushes every row under the finger. A new native instance, a sign-out or lost sign-in, and any accepted action drop a waiting notice. |
| `ownership.c` `spotify_release_begin()` / `release_step()`; `local_handoff.c` | A local play tapped on a stock screen while Spotify holds the audio is still answered there, once, by the stock toast. Every refusal or failure of that hand-off now says "Couldn't play. Try again" instead of a Spotify error. The hand-off's own Stop failure is said only by `release_cancel`, with no second `sp_say`. A Stop that cannot be sent at all now also says it (before, nothing was said while hidden). "Stopping Spotify..." and `lh_gate`'s "Stop Spotify first" are unchanged. |

The actionable error screens (the service screen, sign-in recovery, list error cards with Try again or Wi-Fi) are
unchanged.

## Proof (host)

`make -C ui/tests/spotify all` passes: 513 scenes, 405,434 geometry checks, sanitizers, gates and parsers. The MIPS
build (`scripts/build-ui.sh`) passes. The flows are `track_change_flows()` (Y1–Y9) and `between_flows()` (Y10–Y12) in
`geometry_test.c`. Each step is measured by counting every `LV_EVENT_INVALIDATE_AREA` pixel inside the circle (out of
101,780). Medium font (Small differs only in Square's "named" step: 15,763):

| Step | HEAD px | First candidate px | This candidate px |
|---|---|---|---|
| Full circle: song ends (busy) | 26,823 | 8,267 | 8,267 |
| Full circle: next song loads | 101,780 | 101,780 (old art leaves) | 3,663 (old name, art and ring stay) |
| Full circle: next song named | 101,112 | 18,484 | 0 (name waits for its art) |
| Full circle: its art lands | 101,780 | 101,780 | 101,780 (name and art together) |
| Full circle: whole-glass repaints per change | 4 | 2 | 1 |
| Square: ends / loads / named / art | 22,728 / 101,112 / 101,112 / 22,201 | 4,050 / 26,060 / 18,288 / 22,201 | 4,050 / 25,864 / 18,484 / 22,201 |
| List under a playing song: ends / loads / named | 52,942 / 3,503 / 57,216; scroll 300→0 | 0 / 0 / 3,503; scroll kept | 0 / 0 / 3,503; scroll kept |

The candidate also passes these checks:

- **Panel tree:** its object count and 20 key widget pointers are identical before and after the change.
- **Title:** set exactly once, and its marquee restarts only for the new title.
- **Artist and state lines:** zero flips.
- **Ring, backdrop and full-circle cover/fades:** zero hide/show flips. The backdrop shows song one's art through the
  end, the load and the naming, then song two's.
- **Stock Home card:** one write per song.
- **Hidden errors:** zero stock toasts. A refused Home pause or next keeps no notice.

New regressions in `between_flows()`:

- the art bound (Y10: the new name over black after 1.5 s, never the old art; the late art then lands). While the
  last song's name and art stay, its heart, shuffle, repeat and lyrics send nothing and say "Wait for the track to
  start": they would otherwise act on the next song under the last one's name;
- the user's Next (Y11: held name, "Skipping...", a pause tap says to wait with zero renders and nothing sent) and
  Previous ("Going back...");
- native's advance (quiet, then "Loading track..." after 2.5 s; a next tap says to wait, and so do shuffle and repeat
  while no queue view names the next song, instead of refusing silently);
- a reconnect under a held name (Y12: Now Playing keeps the title; SpotiDisc Home's card and the stock Home card keep
  the held title too, with "Reconnecting..." (native's words, never the old artist) under it and native's play glyph);
- the armed gap (Stop shows, enabled, and sends Stop);
- a Select from the list ("Loading track..." under the picked name; the list keeps its rows; a row tap says to wait);
- notices dropped by a new instance, a sign-out and an accepted Home pause; the live "Loading track..." winning over a
  notice whose time has not started, which then shows in grey;
- the hand-off's refused Stop and its unanswered Stop, each one toast ("Couldn't play. Try again") and no notice.

Existing tests changed for the new intent: the hand-off refusals expect the neutral words; Home's refused next, previous
and pause expect no notice; the skipped-song notice expects grey; the list expects no notice and unmoved rows (Y8).

## Final repair validation

Independent review cleared the transition/artwork lifetime, reply-origin,
release-message and notice-priority logic. Its remaining settings/lyrics action
guard and reconnect-title findings were repaired in the narrow
`build/ui-repair-r3.patch`; the coordinating root reviewed that patch and the
latest Y10–Y12 renders at all three font sizes.

The new action regression fails against the pre-repair code and passes with
the guards. The final full UI suite reports **513 scenes, 405,464 checks,
zero failures**, including ASan/UBSan and gates. The old horizontal metric
reported minimum touch clearance 8.1 px and text clearance 10.2 px; these are
not radial edge-clearance results. Minimum target size was 36 px. Outputs:
`build/ui-repair-r3-all` and `build/ui-repair-r3-png`.

Final MIPS `build/ui-repair-r3-mips/mq_ui` SHA-256:
`93cf9dad983b278a9ad26f828c8e285e253f3ea7a2a6dece601623fffc78bb4b`.
The artwork decoder is unchanged:
`9e6920e8bf6afdfc77e224ecbebd083f2796b0cd0b081506f700b3165a38d864`.
Only the three reconnect-Home frames differ from the previous 513-frame
baseline; the action guards have behavioral assertions rather than new pixels.
`docs/SPOTIFY-UI.md` now describes the final notice and transition behavior.

## Open

- Remaining device check (root): full transition coverage in Full circle and Square; the
  stock Home card while SpotiDisc is hidden; a hidden failure, then reopening SpotiDisc. In Full circle, check that
  the next song's name appearing up to 1.5 s late with its art reads as one change, and how long the 360 px decode
  actually takes on the X2000. The 20 October checks covered transport commands,
  natural advance, real artwork screenshots and scrolled-list preservation across
  Next, but did not measure continuous flicker or every error path.
- `home.c` `home_set_now_playing()` still rewrites both labels on every call. Local playback calls it on every player
  frame. The gate test pins `home.c` to Spotify-only deltas from the snapshot, so the dedupe was not made there. The
  Spotify path writes it once per song.
