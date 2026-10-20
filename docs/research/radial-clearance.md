# Radial glass clearance (#60)

The SNOWSKY DISC display is **physically circular, 360×360, not square**: centre (180,180), radius 180. Touch targets
need ≥ 8 px clearance from the glass, text ≥ 6 px, targets ≥ 36 px (keyboard letter cells 34×40).

## The metric

Clearance of a pixel rect is **180 minus the distance from (180,180) to its farthest outer corner**, using pixel edges
(the rect covers `x1..x2+1`, `y1..y2+1`). The farthest point of an axis-aligned rect from the centre is always one of
those corners. A clearance of c or more means the rect lies inside the inset circle of radius 180 − c:

| Rule | Inset circle | What is measured |
|---|---|---|
| touch ≥ 8 px | r ≤ 172 | the **hit area**: `lv_obj_get_click_area()` (coords plus `ext_click_area`), clipped by every ancestor that is not `OVERFLOW_VISIBLE`, a conservative approximation of `lv_indev_search_obj()` descent (overflow-visible ancestors are not clipped) |
| text ≥ 6 px | r ≤ 174 | the label's area clipped by its ancestors |

This supersedes the earlier **chord** metric used by `ui/tests/spotify/geometry_test.c` and
`integrations/tests/flavor_render/flavor_render.c`. That metric took the horizontal gap from the rect's left and right
edges to the circle at its top and bottom rows. Near the top and bottom of the glass the circle runs steeply, so a
horizontal gap overstates the real gap to the rim at every corner. For example, Back at 84,34 (44×44) read
**9.3 px** under the chord metric, but its corner (84,34) is hypot(96,146) = 174.7 px from the centre, so it clears the
glass by only **5.265 px**. With its 4 px `ext_click_area`, the hit area's outer corner extended about 0.3 px beyond the rim.

A clearance figure from before this change (the "9.3 px" Back, "corners clear by 9.6 px" for the list column, the
earlier keyboard table, the 513-scene pass, and the flavor renders that passed with 4377 checks) does **not** show
radial clearance. Each one must be measured again with this metric.

The audit covers registered actions, not every clickable object. The Now Playing progress ring is a deliberate
rim-scrubbing exception: it becomes clickable when seeking is supported, uses a custom band hit test and a 24 px
gesture extension, and registers its event handler directly rather than through the action registry. Its gesture
behavior has separate tests; the 8 px button-clearance claim does not apply to this ring.

## Shared-scene results

`make -C ui/tests/spotify run` measured 513 scenes at all three font sizes.

| Measurement | Failures |
|---|---|
| Old chord metric, before the layout changes | 0 (worst touch 8.1, text 10.2) |
| Radial metric on drawn bounds, before the layout changes | 454 |
| Radial metric on hit areas, before the layout changes | 573 |
| After the layout changes, hit areas enforced | **0** (405476 checks; worst touch hit area 8.0 px, worst text 8.5 px, smallest target 36 px, smallest key cell 34×40) |

Radial failures that the chord metric missed, and how each was fixed (all drawn targets stay ≥ 36 px):

| Target | Before (radial, hit area) | Fix | After |
|---|---|---|---|
| Back `nav.back` 84,34 44×44, ext 4 | 5.3 drawn / −0.3 hit | x 84→90, ext 4→0 | 8.5 |
| List header `spotify.list.back` y 38, up to 204 wide, ext 4 | 5.2 / −0.4 | `TITLE_Y` 38→42, ext 4→0 (width kept, so titles are not truncated further) | 8.4 |
| List column 52..308 × 88..296 (row hit areas at its bottom corners) | 7.3 | `COL_H` 208→206 | 8.6 |
| List mini-player `spotify.nowplaying.open` 105,296 150×40, ext 4 | 6.9 / 1.6 | y 296→294 (still directly under the column), ext 4→0 | 8.5 |
| Home Recent / Settings pills 102 / 184, y 302, 74×36, ext 2 | 3.8 / 1.1 | 104 / 184, y 298, 72×36, ext 0; the card and idle slot move up 1 (242→241, toggle 246→245); legacy centred Settings x 143→144 | 8.3 |
| Lyrics header `spotify.lyrics.close` 110,18 140×36, ext 6 | 3.5 / −4.4 | 114,22 132×36, ext 0 | 8.8 |
| Lyrics lines, box 44..316 × 60..300 | 7.4 | `LYR_Y` 60→64, `LYR_BOX_H` 240→234 | 8.8 |
| Now Playing collapse 158,16 44×36, ext 6 | 7.7 (hit) | ext 6→5 | 8.9 |
| Keyboard row 3: z at 35, Backspace 38 wide | 7.2 | row x 35→36, Backspace 36 wide | 8.0 |
| Keyboard row 4: 123 / space / Search at 68, 52+76+96 | 5.4 | 73, 52+66+96 (x 73..287) | 8.5 |
| Service screen code text 110..249 at y 318 | 5.4 (text) | 120 wide at x 120 | 9.1 |

Two of these sit exactly at the limit. Keyboard rows 1 and 3 clear by 8.02 and 8.04 px, the most a 10-key row with
34 px cells allows.

## Regression

`radial_rule()` in `geometry_test.c` runs on the real `H1-home-idle` scene at each font size:

- It rebuilds the old Back (84,34, ext 4) and audits the whole scene. The audit must fail exactly that one target, and
  the radial clearance must be 5.265 px where the chord gap is 9.3 px.
- It also audits the current Back position with the old 4 px extension: its drawn bounds pass, but its hit area
  must fail exactly once. This catches accidentally measuring drawn bounds instead of touch bounds.
- It then restores the shipped Back and audits again. There must be no failures, and the Back hit area must lie
  inside the 172 px circle.

As a mutation check, the chord metric was put back in a scratch copy of the test. The regression then failed on all
three font sizes: the chord metric reports 9.28 px for the old drawn Back instead of 5.265 px. With hit areas audited,
the chord metric still flagged that one target, but only because its 4 px extension stuck out.

## Flavor renders

`flavor_render.c` uses the same radial hit-area metric and measures extended touch areas for host/module overlap.
Fresh r7 trees pass 23 cases / 4,389 checks. The module-owned diskOS Apps tile is now a hard assertion; removing its
old 4 px padding improves its clipped hit-area clearance from 7.6 to 9.9 px. Other host-owned launchers remain
informational measurements. See [flavor UI validation](flavor-ui-validation.md) for scope and retained host limitations.

All of this is host evidence only, not device proof.
