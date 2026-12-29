# Spotify screen: visual scale

The SNOWSKY DISC display is a physically circular 360x360 panel (centre 180,180, radius 180). Touch targets clear
the glass by at least 8 px, text by at least 6 px, and targets are at least 36 px. `ui/tests/spotify/geometry_test.c`
measures every built object against these rules.

## Icons (`ui/spotify_catalog.c`, `ICON_*` / `TARGET_*`)

One glyph size and one round touch target per role. Icons do not follow the font-size setting.

| Role | Controls | Glyph | Target |
|---|---|---|---|
| Secondary | heart, lyrics, shuffle, repeat, list, stop | 22 px | 44 px |
| Transport | previous, next | 26 px | 52 px |
| Primary | play / pause (and Stop in the armed gap) | 24 px | 60 px green disc |

- The heart exists only in the 28 px icon font, so it is drawn scaled to 22 px (`HEART_SCALE`).
- The lyrics icon is drawn from primitives: a speech bubble with two lines of text. The subsetted icon fonts contain
  no text or quote glyph.
- Now Playing's collapse control is a bare 18 px chevron-down, with no text or logo.

## Gestures, Home and retry

At the Back edge and at 12 o’clock the first movement decides who gets the touch.
Disco moves the Back edge to 3 o’clock when the side controls are on the left. Follow the
ring to scrub. Swipe inward for Back or Quick Settings. A tap leaves the
playback position alone. Crossing the top stops at the start or end.

Stock Home shows the current cover in themes with a cover slot. Hidden polling can
delay a cover change by five seconds. After a track fails, the stock transport
opens Now Playing so the listener can see the reason. **Try again** matches
the track URI against the current list. It can reopen the first page of Liked
Songs for an unfiltered pick from that page. If the track has moved out of
reach, the listener picks another song. Never reuse a stale row index.

## Corner radii (Spotify Encore)

| Element | Radius |
|---|---|
| Artwork: list rows, Home tiles and card, album/playlist header cover | 4 px (`R_ART`) |
| Now Playing's 148 px cover | 6 px |
| Cards and tiles: Home tiles, mini-player, list row highlight, Settings entries | 8 px (`R_CARD`) |
| Buttons, chips and search fields | full pill |

## Colour

Colour does not follow the system theme:

- Background: black.
- Surfaces: #1F1F1F and #2A2A2A.
- Accent green #1ED760 (Spotify's green; a colour, kept): the active state, progress, the primary action, a chosen
  setting.
- Soft orbit uses ivory #F2EEE6 and burnt orange #BB4926 on the player.
- Error pink #F3727F.

The Home collection tiles use diagonal gradients, from top-left to bottom-right:

- Liked Songs: #450AF5 to #C4EFD9 (Spotify's own).
- Albums: #8E1840 to #F2AE7E.
- Playlists: #0E2A66 to #7CC8E4.

## Toasts

While the Spotify screen is on the glass, `ui_toast` draws Spotify's own toast (`ui_toast_route`, `build_toast` in
`ui/spotify/build.c`): a #2A2A2A pill with a #3E3E3E hairline, Montserrat 14, centred at y 40, at most 216 px wide. It
sits in the upper chord, above sheets and the keyboard, and never covers play/pause, the transport row, Home's
mini-player or a list's Now Playing pill. Taps pass through; it hides after 2.2 s.

While Riffnook is hidden, background messages do not open a stock Home popup. A message is retained for up to
60 s and can appear inline in secondary grey for 6 s on Now Playing or Riffnook Home's card, while a track plays
and no live state message needs that line. Lists never move to make room for a notice. Refusals and delayed failure
replies for commands sent from firmware Home are dropped. A new native instance, sign-out, lost sign-in or an
accepted action clears the old notice. The full sign-in and recovery screens remain actionable.

A failed user request to switch to local music gets one neutral answer: "Couldn't play. Try again".

## Track transitions

Loading a track preserves the catalog rows and scroll position. Only a catalog replacement, such as a search or
library load, clears the list. Now Playing keeps its layout and controls stable and refreshes metadata once per
track. In Full circle, the old backdrop stays with the old title; a new title may wait up to 1.5 s for its artwork so
both arrive in one repaint. At that limit the new title appears without the old track's artwork. Artwork is never
retained across a native instance or playback epoch. The seek ring stays visible but cannot be dragged during the
transition. A transport tap that cannot yet be accepted says "Wait for the track to start".
Heart, shuffle, repeat and lyrics also refuse during the artwork wait, so they cannot act on a different song from
the one displayed. While reconnecting, the cards retain the last known title but show the live reconnect state.

## Sign-in problems

Every signed-out screen has an action. The layout is the same throughout:

- the Riffnook mark, a title and a two-line hint;
- either one green pill centred at y 248, or the recovery screen's two 104 px pills (green on the left, an outline
  Sign out on the right, which asks for confirmation first).

The single sign-in pill grows to fit its words and is at least 160 px wide. A two-line title moves the hint down one line.

v8.7 native stays up after it refuses the saved sign-in. A UI that knows `auth_recovery` opts in on each STATUS
(`"auth_reason":1`), and STATUS then says why:

| Reason | Title | Buttons |
|---|---|---|
| `premium_required` | Spotify Premium needed | Sign in, Sign out |
| `credentials_refused` | Saved sign-in refused | Sign in, Sign out |
| `authentication_failed` | Couldn't sign in | Sign in, Sign out |
| `client_banned` | Spotify can't be reached / from DISC right now | Try again, Sign out |
| `logout_failed` | Couldn't sign out | Try again |

A refused sign-in can still be stored on the DISC. Sign in and the Try again button for `client_banned` send
Authorize, which removes the refused sign-in before pairing again. Without Wi-Fi, the left button opens Wi-Fi
settings. The right button still offers Sign out, which asks for confirmation and sends Logout locally.

After `logout_failed`, removal is uncertain. Try again repeats the confirmed Logout even without Wi-Fi.

When INFO advertises `auth_recovery:1`, "Couldn't save your sign-in" and "Sign-in may not be saved" offer Sign in and
Sign out the same way. The UI discovers the flag with a second, v8 INFO, sent only to a native that the v7 INFO showed
to be v8 (native/CONTRACT-v8.md, "v8.7 UI side"). An older native keeps Restart sign-in, which sends `recovery_retry`
or Authorize. If native refuses it, the same button becomes Restart Riffnook, which restarts the player service
([ERROR-UX.md](ERROR-UX.md)). Without the opt-in, a refused saved sign-in reads as plainly signed out ("Listen on DISC",
Sign in).

Failure screens show a reference code under their pills ("Code A-06"). The codes are listed in
[ERROR-UX.md](ERROR-UX.md).

During a brief poll miss, the screen keeps its words and its buttons, disabled.

## Errors

[ERROR-UX.md](ERROR-UX.md) defines every failure by layer:

- **S:** Riffnook's own player service.
- **W:** Wi-Fi.
- **T:** the clock.
- **N:** Spotify's servers.
- **A:** the account.
- **P:** playback.
- **L:** lists.

For each, it gives the words, the escalation, the actions and the reference code.

**The local player service.** When it does not answer, the screen goes through these stages:

- For 2 s, the last screen holds.
- Then "Starting Riffnook" with its reason.
- From 12 s, "Riffnook isn't responding". It shows a real countdown to the next check, and offers Restart Riffnook
  (green, y 214) and Try now (outline, y 272), with the code at y 318.
- Then STUCK, which offers Restart DISC. A service that keeps respawning (v8.8 process uptime) goes there as soon as
  the 2 s hold ends: "Riffnook keeps stopping", Code S-17.

"Spotify" is never used for a local fault.

**Native's reasons (v8.8).** A native that lists `status_detail` is asked for diagnostics on each STATUS
(`"detail":1`). The sign-in recovery screen then names how Spotify failed: "Spotify asked DISC to wait" (N-02),
"Spotify is having trouble" (N-03), "Spotify connection lost" (N-04), or "Can't reach Spotify" (N-01). Now Playing says
"DISC's audio stopped. Try again" when the DISC's own audio failed, "This track isn't available" (with Back only), and a
short reason while a track is restored ("Spotify is having trouble..."). Its state line is 272 px wide (x 44) so that
the longest of these fits whole at every font size.

## Lists

Every list view has the same header. The back chevron and the title form one back button, centred at the top of the
glass (y 38..78, at most 204 px wide). There is no logo and no range subtitle.

When native advertises `filter` (v8.5), Liked Songs, Albums and Playlists show a search pill under the title. The pill
opens the round keyboard; a submitted query sends `library_filter`. While a filter is active, the pill shows the query
and a clear (x) control. An opened album or playlist keeps its compact header: cover, name, Play and Shuffle.

## Settings

Home's Settings pill opens Settings:

- Album art: Square or Full circle.
- The Spotify account entry, which opens the full-screen sign-out sheet.
- About Riffnook, which opens a full-screen sheet with the Riffnook mark, the build version, the disclaimer and
  Close. The name and disclaimer come from `ui/product.h` (`PRODUCT_NAME`, `PRODUCT_DISCLAIMER`).

## Naming and the mark

The app is called Riffnook. Every on-screen use of the name goes through `PRODUCT_NAME` in `ui/product.h`.
"Spotify" stays only where the text means the Spotify service or account ("Sign in to Spotify", "Spotify Premium
needed", "Spotify account").

[Soft orbit](../installer/art/record.svg) is the Riffnook mark. On the black player screen the orbit is ivory
and the record is burnt orange. The Home header uses a 24 px mark. The launcher, sign-in, recovery and About
screens use 40 px. Run `python3 ui/tools/gen_product_mark.py` to rebuild the coverage masks and
`python3 installer/art/render.py` on a Mac with librsvg to rebuild the installer icons. Account surfaces use a person glyph
(`account_glyph`). Internal names (files, actions, `spotify_*` symbols, `DISC_SPOTIFY_*`) keep their legacy prefix.

The choice is stored in `/usr/data/disc-spotify/ui-settings` as the line `album_art=square` or `album_art=circle`.
The file is written atomically: an exclusive 0600 temp file, then fsync, then rename. Anything unreadable means
Square.

With Full circle, the worker fetches the same 300 px image and `diskos-artdec spotify360` decodes it to 360x360, about
380 KiB as RGB888. The art cache budget is 1 MiB. Over the art, Now Playing draws:

- an even 40% black scrim;
- a top fade under the chevron;
- a gradient to 80% under the title and transport.

If the 360 px decode fails, for example with an older decoder, the 148 px decode is stretched over the glass instead.
