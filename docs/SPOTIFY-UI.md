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
- Spotify green #1ED760: the active state, progress, the primary action and a chosen setting.
- Error pink #F3727F.

The Home collection tiles use diagonal gradients, from top-left to bottom-right:

- Liked Songs: #450AF5 to #C4EFD9 (Spotify's own).
- Albums: #8E1840 to #F2AE7E.
- Playlists: #0E2A66 to #7CC8E4.

## Toasts

While the Spotify screen is on the glass, `ui_toast` draws Spotify's own toast (`ui_toast_route`, `build_toast` in
`ui/spotify/build.c`): a #2A2A2A pill with a #3E3E3E hairline, Montserrat 14, centred at y 40, at most 216 px wide. It
sits in the upper chord, above sheets and the keyboard, and never covers play/pause, the transport row, Home's
mini-player or a list's Now Playing pill. Taps pass through; it hides after 2.2 s. Hidden, the stock toast is used.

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
- The build version.

The choice is stored in `/usr/data/disc-spotify/ui-settings` as the line `album_art=square` or `album_art=circle`.
The file is written atomically: an exclusive 0600 temp file, then fsync, then rename. Anything unreadable means
Square.

With Full circle, the worker fetches the same 300 px image and `diskos-artdec spotify360` decodes it to 360x360, about
380 KiB as RGB888. The art cache budget is 1 MiB. Over the art, Now Playing draws:

- an even 40% black scrim;
- a top fade under the chevron;
- a gradient to 80% under the title and transport.

If the 360 px decode fails, for example with an older decoder, the 148 px decode is stretched over the glass instead.
