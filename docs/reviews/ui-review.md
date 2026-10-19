# Spotify UI production-readiness review

Reviewed on 2026-10-19. Scope: `ui/spotify_catalog.c` and its included parts (`ui/spotify/*.c`, `ui/spotify_keyboard.c`,
`ui/spotify_art.c`), `ui/catalog_ipc.c`/`.h`, `ui/spotify_json.h`, and `ui/tests/spotify/`. Every finding below comes
from reading the code. Rendered host frames were used only to confirm what a state looks like. Nothing was checked on
the device.

## Baseline

- `make -C ui/tests/spotify all OUT=/tmp/ui-review-out -j8` passes every suite:
  - geometry: 300 scenes, 226,490 checks, 0 failures. The worst touch clearance is 8.1 px, the worst text clearance
    7.3 px, the smallest target 36 px, and the smallest key cell 34x40.
  - catalog parse: 309 checks.
  - art worker, artdec, receiver guard, theme pass, gate order and volume reply: all pass.
- `geometry_test.c` builds with 3 compiler warnings (see T5).
- Idle invalidation from the perf probe is 0 px for Home, lists and lyrics. Now Playing invalidates about 2.4k px per
  poll.
- The IPC/JSON layer is in good shape. Every `text()` copy is length-checked against its destination. Token arrays fit
  the worst-case STATUS (about 440 tokens of the 640). Array counts are bounded by `page_size <= CAT_PAGE_MAX`. Art
  chunks are base64-checked into a fixed buffer, and request builders check `snprintf` truncation. No buffer overflow
  was found.
- Two lifetimes were checked and do not leak:
  - The `label_text()` copies are freed by the delete callback.
  - Art pixels are freed on every path in `art_collect`, `art_free` and the worker.

---

## P1: blocks a production release

### P1-1. A failed pair-code fetch leaves sign-in at a dead end
- **Where:** `ui/spotify/commands.c:181-197`, `ui/spotify/commands.c:247`, `ui/spotify/render.c:443-445`,
  `ui/spotify/render.c:457-468`, `ui/spotify_catalog.c:507-517`
- **Scenario:**
  1. The user taps Sign in and native reaches `awaiting_user`.
  2. The single `CAT_PAIRING` request times out (1.5 s) or is refused.
  3. The handler sets `code_fetched=true` and `update_deadline()` only clears it when the authorization id changes, so
     line 247 never fetches again.
  4. The screen then reads "Pair your Spotify account / On your phone or computer, open the link below", but there is
     no link and no code: the URL is only drawn inside the `display_code` branch.
  5. The only control is Cancel. The user waits up to 4 minutes for expiry, or has to leave and re-enter the screen
     (which is what resets `code_attempt`).
- **Fix:** On a failed or refused PAIRING, leave `code_fetched=false` and retry with a backoff (for example every 2 s)
  while `awaiting_code()`. Always show the URL while awaiting. If no code is shown, use the hint "Getting your code..."
  rather than "open the link below".

### P1-2. Signed-out error states tell the user to act but offer no action
- **Where:** `ui/spotify/render.c:451-452`; `can_enroll()` at `ui/spotify_catalog.c:493-498`
- **Scenario 1:** `save_unconfirmed` or `vault_failed` shows "Saved sign-in needs recovery / Restart Spotify to check
  saved sign-in". There is no Restart, Sign in or Retry button, and the UI cannot restart native.
- **Scenario 2:** Any other signed-out `error` (for example `setup_required`, `recovery_required`, `operation_failed`)
  shows "Sign-in unavailable / Try again when you're ready", but there is no button. `can_enroll()` admits only
  `authorization_failed` with a non-zero id.
- **Both:** Only the corner Back remains. A geometry scene exists for neither state.
- **Fix:**
  - Give each terminal state exactly one primary action: Sign in again (re-enroll), or a "Restart Spotify" that asks
    native or the service to restart.
  - Never write "try again" without a control that does it.
  - Add the scenes `A14-vault-failed` and `A15-signin-error`.

### P1-3. Opening or waking the Spotify screen flashes the "Connecting to Spotify" screen
- **Where:** `ui/spotify_catalog.c:594`; `ui/spotify/render.c:402-411` and `ui/spotify/render.c:428-430`;
  `ui/spotify.c:17-20`
- **Scenario:**
  1. `spotify_catalog_visibility(true)` sets `valid=ever_valid=false`.
  2. `render()` then computes `offline = !valid && (!ever_valid || ...)`, which is true, so `body` is false.
  3. The auth panel shows "Connecting to Spotify / Using the sign-in saved on this DISC" over Home, a list or Now
     Playing until the first STATUS reply.
  4. This happens on every screen open (`screenmgr.c:109`) and every wake from panel-off, because `spotify_screen_sleep`
     toggles visibility.
  5. With a busy native (a STATUS can take up to 1.5 s) the user sees a sign-in-style screen while already signed in
     and playing.
- **Note:** The 2 s "brief miss keeps the last screen" hold at `render.c:404-406` was meant to prevent this, but
  resetting `ever_valid` defeats it.
- **Fix:**
  - Do not clear `ever_valid` on visibility. Treat the re-pin as a brief miss: keep the last screen with actions
    disabled, and fall back to the connecting screen only after the same 2 s threshold.
  - Add a test that asserts the first `render()` after `visibility(true)` from Now Playing keeps `now_panel` visible.

### P1-4. The physical keys and the sleep timer never reach Spotify
- **Where:** `ui/ui.c:372-381`; `ui/main.c:2946` ("The player owns the physical keys");
  `ui/main.c:3211-3220`; `power.c:95-100`; `docs/ROADMAP.md` UI-8
- **What the code does:**
  - `spotify_transport()` is only called from `ui_transport_command`, which only Home, Quick Settings and the stock
    Now Playing buttons use.
  - The hardware play/pause, next and previous keys go to the stock player. Spotify playback cannot be paused from the
    side buttons.
  - The sleep timer decides on the stock `playing` flag and sends the stock toggle (`0201000C0000`). It never consults
    `spotify_owns_audio()` and never calls `spotify_transport`. A "pause after 30 min" timer therefore either disarms
    silently or toggles the stock player while Spotify keeps playing. Which one happens depends on how the receiver
    reports state; it is not verified on the device.
- **Fix:**
  - Route player key frames and the sleep-timer pause through `spotify_transport()` whenever `spotify_home_source()`
    is true.
  - In `power_sleep_decide`, treat "Spotify playing" as playing.
  - Add tests for both paths. This is ROADMAP UI-8; it needs to be in before release.

---

## P2: fix before a broad beta

### P2-1. A ring scrub is not tied to the track it started on, and an aborted scrub leaves the ring thick
- **Where:** `ui/spotify/commands.c:507-547` (`ring_scrub`)
- **Scenario 1:**
  - `PRESSED` records `scrub_from`, `scrub_moved` and `scrub_restore`, but not the playback generation or the length.
  - If the track auto-advances while the finger is down, `RELEASED` computes `target` from the new track's length and
    sends `CAT_SEEK` with the new generation.
  - The next song then jumps to the old song's relative position (for example 95%).
- **Scenario 2:** If `progress_numbers()` fails mid-scrub (track ended, duration lost), line 529 sets
  `scrubbing=false` and returns. It does not restore the arc width (stays 8) or the knob opacity (stays visible).
- **Fix:**
  - Store `scrub_generation=client.state.playback.generation` on PRESSED, and cancel the scrub (restore the value, send
    no seek) if it differs at VALUE_CHANGED or RELEASED.
  - Move the "restore ring style" lines into one `scrub_end()` and call it on every exit path.
- **Test gap:** No test covers either case.

### P2-2. Refusals produce misleading toasts
- **Where:** `message()` at `ui/spotify_catalog.c:473-486`; toast at `ui/spotify/commands.c:238-240`
- **Problem:**
  - Every code `message()` does not know falls through to "Couldn't load. Check Wi-Fi". Examples:
    `save_forbidden`, `save_unavailable`, `queue_unavailable`, `playback_state`, `operation_limit`, `setup_required`,
    `catalog_terminal`, `invalid_parameters` and `stale_instance` (see `native/CONTRACT-v8.md` "Error codes").
  - Tapping Like on a forbidden account, a refused seek, or a refused Next on a disabled queue therefore tells the user
    to check Wi-Fi. The contract asks the UI to hide save after `save_forbidden` and to toast transient failures.
  - The no-reply toasts are jargon: "Selection unconfirmed" and "Request did not respond".
- **Fix:**
  - Give `message()` a per-command mapping. Controls get "Couldn't pause/skip. Try again" style copy; queue and save
    errors go through `queue_message()`. The fallback becomes "Something went wrong. Try again".
  - Reword the no-reply toasts to "Spotify didn't answer. Try again".

### P2-3. Toasts cover the primary controls and ignore the Spotify styling
- **Where:** `ui/toast.c:32-50` (bottom at y 296, up to 230 px wide, `TF(USER_16)`, `TC(SURFACE_RAISED)`)
- **Covered areas:**
  - A one-line toast covers about y 252..296; a two-line toast covers about y 232..296.
  - On Now Playing that is the play/pause disc (y 258..318) and Previous/Next (262..314).
  - On Home it is the mini-player card (242..294); in lists it is the last visible rows.
  - Frequent Spotify toasts land there: "Skipped an unavailable song", "Pausing local music...", "Couldn't switch
    tracks", and the refusals.
- **Taps and styling:** Taps pass through, but the controls are hidden for 2.2 s. The toast uses the theme surface
  and font, not Montserrat/#1F1F1F.
- **Tests:** Not caught, because the geometry harness stubs `ui_toast`.
- **Fix:** Add a toast anchor per screen. For Spotify, place it at about y 150-190 over the cover/title band, or above
  the transport row, and use the Spotify palette. Add a geometry check that a toast never intersects a visible
  enabled target.

### P2-4. List navigation loses context
- **Where:** `ui/spotify/commands.c:592-599`; `ui/spotify/render.c:191-194`
- **Lost scroll position:** Back from an opened album or playlist sends `CAT_LIBRARY_BACK`. The parent window arrives
  under a new catalog generation, `render_list` scrolls to 0, and `page_direction` is 0. The user returns to the top
  of the Albums window, not to the album they opened.
- **Back skips the parent:** Back inside an album while `!can_act()` or `!page_current()` (an album still opening, a
  control or catalog request in flight) does not go back one level. It drops straight to Home (line 599).
- **Fix:**
  - Remember the opened row index per list level and scroll to it when a BACK window arrives.
  - While the list is loading or busy, make Back cancel to the parent (re-send BACK, or queue it) instead of jumping
    to Home.

### P2-5. Endless animations keep the main loop at 200 Hz while the panel is on or dimmed
- **Where:**
  - `ui/spotify/render.c:335`: the Now Playing title marquee, `LV_LABEL_LONG_SCROLL_CIRCULAR`, whenever the title is
    longer than 220 px.
  - `ui/spotify_keyboard.c:52-57`: the caret blink, `LV_ANIM_REPEAT_INFINITE`.
  - `ui/main.c:3367-3369`: `busy = lv_anim_count_running() > 0`, then a 5 ms loop cap.
- **Scenario:**
  - Leave Now Playing on a long title and the screen dims (`bl_state==1`; visibility only drops at `bl_state==2`).
  - The loop runs every 5 ms and redraws the 220x26 marquee about 30 times a second until the panel turns off.
  - Leaving the keyboard open does the same.
- **Fix:**
  - Stop the marquee after one or two passes, and stop it when the panel dims (pass the dim state into the screen).
  - Make the caret blink a 530 ms `lv_timer`, not an animation, so it does not count as "busy".

### P2-6. Too many full renders and polls when nothing changes
- **Where:** `begin()` render at `ui/spotify/commands.c:42`; replies at `ui/spotify/commands.c:172` and `:241`; queue
  chain at `:251-252`; cadence at `:134-139`; pair-code ticks at `:138` and `:255`; `wifi_link()` at
  `ui/spotify/render.c:423`, `:454`, `:469`
- **Renders per poll:** Each poll cycle runs `render()` four times: begin(STATUS), the STATUS reply, begin(QUEUE),
  and the queue reply. Each render walks every view, measures text widths, and calls `lv_obj_update_layout(list)`
  twice (`fades_update`, `art_schedule`).
- **Rates:**
  - About 8 renders per second on screen and 4 per second while the screen is hidden.
  - The hidden 1 Hz STATUS and queue polling continues forever, even when signed out or when Spotify does not own
    audio.
  - While a pair code shows, the tick is 100 ms and `render()` runs 10 times a second to update a countdown that only
    needs 1 Hz.
  - `wifi_link()` calls `getifaddrs()` every 2 s, including while hidden.
- **Fix:**
  - Drop the unconditional render in `begin()`; render once per completed exchange chain.
  - When hidden and `!spotify_home_source()`, back off to 5-10 s.
  - Tick the pair-code countdown at 1 Hz.
  - Skip `wifi_link()` unless the auth or recovery panel is visible.

### P2-7. Artwork forks a process per thumbnail and is thrown away on every window change
- **Where:** `ui/spotify/artwork.c:121-133` (entries bound to the catalog generation are freed); `ui/art.c:449` (a
  `fork()`/`execv` of the decoder per job); `ui/spotify_art.c:133-166` (a tmpfs write and read per job)
- **Cost:**
  - A full window of 20 rows means 20 fork/exec cycles of the UI process, which has threads and a large address space.
    Each fork also does a tmpfs write and BMP read-back, behind a global decode lock.
  - Every page turn, every Back to the parent list, and every reopen creates a new generation. All thumbnails are then
    refetched in 3 KiB chunks and decoded again, even when native re-issues the same image.
- **Why it matters:** This is the most expensive work in browsing, and the DISC CPU is small.
- **Fix:** Short term, keep decoded pixels keyed by `(instance, epoch, image_id)` across generations when native
  re-issues an identical handle. The display binding can stay exact; only the cache key needs to change. Longer term,
  decode the 64 px JPEGs in-process (or with a persistent decoder process) instead of fork/exec per image.

### P2-8. The "split" file is still one big state machine (UI-9 is only cosmetic)
- **Size:** `spotify_catalog.c` `#include`s eight `.c` parts, the keyboard and the art worker into one translation
  unit. That is about 3,300 lines, 224 KB of source and about 200 file-scope statics. Many lines exceed 150 columns;
  `catalog_ipc.c:44` and `:302` are over 500.
- **Overlapping predicates:** 15 hand-written `can_*` predicates repeat the same 8-10 clauses: `visible`, `valid`,
  `!logout_pending`, `control_wait==CAT_STATUS`, the busy and poll checks, `grant_present`, `native_pinned`, and so on.
  See `spotify_catalog.c:301-357, 416-444, 493-505`, `queue.c:28-43` and `commands.c:487-491`.
- **Implicit state machine:** Twelve independent "in flight" flags make up one implicit machine:
  - `control_wait`, `queue_wait`, `setting_wait`
  - `sw`, `rel`, `lp`, `shuffle_after`
  - `scrubbing`, `logout_pending`
  - `open_grace`, `retry_hold`, `seek_hold_until`
- **Render-order dependence:** `render()` depends on call order. `render_list()` hides the shared header and
  `render_settings_page()` shows it again (see P3-1).
- **Fragile dispatch:** `card_button()` chooses its action by comparing the button's label text with "Continue"
  (`commands.c:377`).
- **Fix:**
  - Introduce one `sp_gate` struct computed once per render (identity ok, idle, catalog free, playback free) and build
    each `can_*` from it.
  - Fold the wait flags into one `pending_op` enum with its own deadline.
  - Give the list header a single owner.
  - Store the card action in a static, not in label text.
  - Then split into real translation units with a small shared header.

---

## P3: polish and hygiene

1. **The Settings page repaints its header on every poll.** `render_list(false)` calls `header_title(false)`, which
   hides `title_back`, and then `render_settings_page` shows it again (`ui/spotify/render.c:202`,
   `ui/spotify/settings.c:94`). Each HIDDEN flip invalidates the header box, about 4 times a second. The perf probe
   does not cover Settings.
2. **The lyrics header truncates the song name to 100 px.** `ui/spotify/lyrics.c:162`: the rendered frame shows
   "Native Posit...". The 140 px pill has room for about 104 px of text; widen the pill (the chord at y 36 is wide
   enough for about 200 px) or drop the chevron gap.
3. **Now Playing shows a blank title while reconnecting** if no track was named. `render.c:355` returns `""` (scene
   N8-wifi-reconnecting: an empty band above "Reconnecting..."). Show the held or last title, or "Spotify".
4. **The corner Back sits off-centre** at 84,34 on Home and the sign-in screens (`build.c:123`). Lists use a centred
   "< Title" (`render.c:148-160`). Use the centred header pattern on Home and sign-in too, for a symmetric top on the
   round glass.
5. **A failed track in a list can be a dead end.** When rows are not retained, `list_card` shows "Couldn't play this
   track" with no button (`render.c:35-38` excludes `playback_failed` from Retry). The pill then opens Now Playing,
   which offers "Back to list" (scene L10). Offer "Try again" or "Choose another song".
6. **"Couldn't load lyrics" is shown in error pink with no action** (`lyrics.c:123-126`). Native caches terminal
   lyrics results, so neither reopening nor waiting helps. Prefer neutral copy ("Lyrics unavailable right now") in
   grey.
7. **Container row titles truncate early at font size 2.** The width is `COL_W-60-34`, 162 px (`render.c:106`).
   `build.c:268-270` first sets a different width (`COL_W-72`), so the width math is duplicated and inconsistent.
8. **Layout math is duplicated with no chord helper.**
   - Clearances are hand-computed in comments: `settings.c:85-86`, `spotify_keyboard.c:11-16` and `:27`,
     `build.c:405-406`.
   - Magic coordinates are scattered through `build.c` (for example 106, 70, 290, 26, 46, 270, 130, 322, 116, 266).
   - Add `chord_half_width(y, margin)` and derive the x and width values from it.
9. **`cat_begin_lyrics` and `cat_begin_seek` skip checks the other builders make.** They skip the `snprintf`
   truncation check, the `now` overflow check and `instance_id()` validation (`catalog_ipc.c:656-668`). They are safe
   today because of fixed-size inputs, but they are inconsistent.
10. **The protocol version is patched by byte index:** `c->request[5]=='7'` becomes `'8'` (`catalog_ipc.c:706`). Pass
    the version into the builders instead.
11. **Dead code:** `ui/spotify_ipc.c` keeps a full legacy `sp_client` (parse, begin, step) that nothing calls. Only
    `sp_now_ms()` is used.
12. **Doc drift:** `docs/SPOTIFY-UI.md` says the 360 px decode is "about 380 KiB as RGB888". `artwork.c:14-15` and
    `:197-231` store about 506 KiB of XRGB8888.
13. **Search copy:** the expired-code screen says "Get a new code to try again", but its button reads "Sign in". Some
    other copy is engineer-speak: "Nothing loaded yet", "Playback closed", "Ending playback...", and "This Spotify
    service can't browse your library yet".
14. **No offline action:** "Spotify isn't responding / Retrying automatically" has no action (`render.c:430`). That is
    acceptable while retries are real, but consider a manual "Try again" after 30 s.

---

## Test gaps

| # | Gap | Where |
|---|---|---|
| T1 | No sanitizer or fuzz build. `cat_parse`, `text()`, `base64_decode`, `fields()` and `query_json()` take hostile socket input, but there is no ASan/UBSan target and no libFuzzer or AFL harness. | `ui/tests/spotify/Makefile:13-14` |
| T2 | Untested states: pair-code fetch failure (P1-1), signed-out `vault_failed`/`save_unconfirmed`/generic error/`denied`/`expired` (P1-2), lyrics `error`/`forbidden`, and the first frame after `visibility(true)` (P1-3). | `geometry_test.c` scene list |
| T3 | Scrub edge cases are not covered: a generation change mid-scrub, PRESS_LOST, and the `progress_numbers()` failure path (P2-1). | `geometry_test.c:1498-1525` |
| T4 | The perf probe skips Settings, the keyboard and the hidden screen, and does not count `render()` calls or animations per idle second. P3-1, P2-5 and P2-6 all pass unnoticed. | `geometry_test.c` perf block |
| T5 | `geometry_test.c` builds without `-Werror`. Line 1688 passes `""` to `%u` (UB, masked because the next line overwrites it), and line 1389 has an unused label. Add `-Werror` as the other targets have. | `Makefile:14`, `geometry_test.c:1389`, `:1688` |
| T6 | No coverage of hardware-key routing, the sleep timer while Spotify plays, toast placement against targets, or `settings_save()` failure (read-only `/usr/data`). | — |
| T7 | `geometry_test.c` is a 2,469-line white-box test that `#include`s `spotify_catalog.c` and pokes its statics. Every refactor (P2-8) breaks it. Add a thin scene API (`sp_test_set_state`, `sp_test_tap(action)`) and move checks onto it. | `geometry_test.c:8` |
