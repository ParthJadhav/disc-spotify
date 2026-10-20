# Flavor UI host-render validation — 20 October 2026

The display is **physically circular 360×360, not square**. Touch targets need ≥8 px
clearance from the glass edge, text ≥6 px, and targets ≥36 px.

This records actual-flavor host rendering for
[portable-runtime-validation.md](portable-runtime-validation.md). The launcher,
styling, Null drawer and corrected radial-clearance checks pass on the final r7 trees.
The earlier chord-based results below are retained as history, not radial-clearance proof.
This is host evidence only, not device or hardware proof.

## What is rendered

`integrations/tests/flavor_render/` builds the SpotiDisc module **inside each prepared
flavor tree** (`build/integration-disco-ui-r7-source` and `build/integration-diskos-ui-r7-source`, hash-checked with
`build-integration.py`'s `validate_prepared`). The host executable comes from that tree's
own objects. It runs in the existing offline build container (`--network none`) with that
image's native gcc.

| Real flavor code | Replaced or scripted |
|---|---|
| LVGL and `lv_conf.h`; `theme.c`/`theme_kit.c` presets and kits; every font; `screenmgr.c` (`SCR_SPOTIFY` registration, visibility); launcher (`apps.c`, Disco `appshelf.c` and its landing page); host Home (`home_set_now_playing` seam); `main.c` seams; the module via the flavor's `spotidisc_catalog.c` | `catalog_ipc.c` socket client (scripted `cat_*` replies with synthetic names, as in `ui/tests/spotify/geometry_test.c`); `sp_now_ms` (fake clock); `ui_spotify_source_ok` (admitted; the real gate prints *refused* because the host has no player IPC); no artwork is decoded |

`theme_kit_for_active` is wrapped at link so that every call the real styling pass makes
inside the SpotiDisc tree is counted, then forwarded unchanged. `main()` and the
hardware loop never run.

```sh
python3 integrations/tests/flavor_render/run.py --out build/flavor-render-<new>
```

The defaults are the Disco r7 and diskOS r7 trees above, prepared with
`scripts/prepare-integration.py` from clean checkouts at the pinned commits.

Each case runs Host Home → launcher entry tap (`screen_current()==SCR_SPOTIFY`) →
SpotiDisc Home → Liked list → Now Playing → Home playing → host Home with SpotiDisc
playing. Disco also re-shows SpotiDisc after `kit_accent_changed()` and returns to host Home with
the host's real `screen_back()`, which the edge swipe and the module's `leave_playing()` fallback
also call. Every SpotiDisc frame is audited with the round-glass rules, and the flavor's styling
pass must touch no SpotiDisc object. A host target drawn over a SpotiDisc target fails the run,
because a tap there reaches the host. Under Null, the harness also requires `null.nav.drawer` to
be hidden on every SpotiDisc frame and shown again on host Home, both before and after SpotiDisc.
The module-owned `apps.spotify` tile is a hard geometry assertion. Other host-owned launcher entries
are measured and printed (`ok`/`NOTE`) but do not fail the run. Overlap checks include extended touch areas.
Cases:

- diskOS: halo at font sizes 0/1/2, halo light, terminal and zine.
- Disco: Ring, Braun, Disco, Null and Squash, each at font sizes 0/1/2, plus Ring light and
  Braun light.

## Fixes in the hook patches (r4, r5)

1. **diskOS launcher tile.** `integrations/flavors/diskos/hooks.patch` now calls
   `spotify_launcher_tile(g_list, spotify_row_cb, "apps.spotify")` in `apps_reload()`, after the
   homebrew apps and before Settings, the same as the stock build's `ui/apps.c`. The tile uses the
   host's grid size (128×108), so the host layout is unchanged. It is the module's own tile with
   `PRODUCT_NAME` and the product mark, kept out of the theme pass. The unused-function warning
   is gone.
2. **Disco styling pass skips SpotiDisc.** The Disco patch now covers `ui/theme_kit.c`
   (pre/postimage pinned). `pass()` returns early on
   `o == media_scope || o == screen_get_root(SCR_SPOTIFY)`. That one line covers both bypasses:
   Ring/Disco/Squash's forced first-show and accent passes, and Null's
   `null_screen_entered()` → `kit_restyle()`.
3. **Null's drawer edge is hidden on SpotiDisc (r5).** The Disco patch now covers `ui/null_theme.c`
   (pre/postimage pinned). It adds `SCR_SPOTIFY` to `null_screen_entered()`'s `hidden` list, next to
   `SCR_NOWPLAYING`. Under Null, the right-rim drawer edge (`null.nav.drawer`, 312,152..359,207, or the
   left rim when left-handed) and its menu are hidden while SpotiDisc is shown. `null_owns_point()`
   stops claiming that rim strip there. Every other screen keeps the drawer, and host Home gets it back.
   SpotiDisc keeps its own Back chevron and Home. The host's Back still returns to host Home. No
   geometry or hit-dispatch change was needed.

## Current results (r7)

`build/flavor-render-r7/` contains **23 cases, 4,389 checks, zero failures** and 211 synthetic frames.
The runner exited 0. Six diskOS cases contribute 930 checks; 17 Disco cases contribute 3,459 checks.
All cases retain the module styling and navigation. Null hides its drawer inside SpotiDisc and restores it on host Home.

The actual hit-area radial metric gives minimum module touch clearance **8.5 px**, text **17.4 px**, target **36 px**
in these selected flavor scenes. The broader shared suite covers 513 scenes, including keyboard and error states,
with 405,476 checks, zero failures, minimum touch 8.0 px and text 8.5 px; ASan/UBSan and snprintf-overlap checks pass.
The rim-scrubbing progress ring is an explicit exception; see [radial clearance](radial-clearance.md).

The diskOS SpotiDisc launcher tile has no extended touch padding: its clipped hit area is 185,74..312,172,
**9.9 px** inside the glass. The previous 4 px padding gave 7.6 px and is now rejected by a hard assertion.
The tile's drawn pixels are unchanged. Final visual inspection covered the actual launcher, Null Home at the largest
font and Squash Now Playing; the drawer no longer covers the module's controls.

Unmodified host launchers remain separate limitations: Ring's landing Open control has −0.4 px radial clearance,
and the Braun shelf row −10.0 px. These are reported as NOTEs, not hidden by the module's pass.

All three final MIPS builds passed; hashes are in [portable runtime validation](portable-runtime-validation.md).
No r7 layout has been installed on the DISC.

## Historical results (Disco r5, diskOS r4, module from `fe2f1b9`)

**Geometry caveat:** these runs measured horizontal distance to the circle's
chord, not the shortest distance to the glass. Their geometry `pass` results
do not establish the required 8 px touch / 6 px text clearance. For example,
the 44×44 Back control at (84,34) reported 9.3 px but has only about 5.3 px
radial clearance. Launcher, theme-exclusion and drawer assertions are unaffected.
The reported clearance numbers below are retained only as historical measurements.

| Flavor / theme | Launcher → SpotiDisc | Styling calls inside SpotiDisc | Geometry of SpotiDisc frames |
|---|---|---|---|
| diskOS halo (font 0/1/2, light), terminal, zine | Apps tile (visible 185,74..312,172), 12.5 px clear; opens | 0 | pass |
| Disco: Disco, Null, Squash (font 0/1/2) | All apps row, opens | 0 (was 596) | pass |
| Disco: Ring (font 0/1/2, light) | Apps shelf → landing → Open | 0 | pass |
| Disco: Braun (font 0/1/2, light) | Apps shelf → landing → Open | none (no kit style) | pass |

There are 23 cases and 4,377 checks, with no `FAIL` lines (exit 0). The same harness run on the
Disco r4 tree fails with 24 `FAIL` lines, all of them under Null: the drawer is shown on 5 SpotiDisc
frames at each of the 3 font sizes, and it covers the Playlists tile on 3 frames at each font size.
r3 had 33 failures. Worst touch
clearance is 9.3 px, worst text clearance 21.6 px, the smallest target 36 px and the smallest
text line 20 px. At the same font size, the Ring, Disco and Squash frames of SpotiDisc are
pixel-identical to Braun's, apart from a 2 px host column at the left rim. Since r5, Null's
frames also differ from Braun's only by that column. Null's SpotiDisc Home differs from r4 only
where the drawer handle was (x 322..350, y 159..201).

Host-owned NOTEs:
- Disco's Apps shelf landing **Open** button is at 93,296..266,337, −0.8 px from the glass.
- The Braun Apps shelf row is −12.7 px from the glass.

Both are host layouts, outside SpotiDisc, and unchanged by these patches.

## Null right-rim drawer handle (fixed in r5)

In r4, Null's drawer edge sat above SpotiDisc Home and covered the right 24×56 px of the
Playlists tile (236,142..335,235). Taps there went to the host. r5 hides the drawer on
SpotiDisc, as Null already does on its own Now Playing (fix 3). Under Null, SpotiDisc has no
drawer, so the host menu is reached from host Home. Hiding the drawer on glass is unverified.

## Remaining notes

- On diskOS halo light, the SpotiDisc tile stays dark among light host tiles. It keeps its own
  styling, as on stock.
- On diskOS, the idle SpotiDisc Home ("Nothing playing") sits 1 px right of Disco and of the
  shared-suite frame. The cause has not been isolated, and it is cosmetic.

## Not covered (hardware or other checks)

- Real taps, rim scroll, edge-back gestures, and the Null drawer on glass, both hidden on
  SpotiDisc and back on host Home.
- diskOS stock-TTC CJK fallback: FiiO's font is not in the tree, so `fontft` falls back on
  the host and non-Latin glyph rendering is unverified.
- Artwork: no decoder runs here.
- The real admission gate with player IPC, and Music Assistant/Sendspin and AirPlay handoffs.
- Device brightness, colour and timing.

Neither flavor's `mq_ui` has been installed on a device. Frames stay in the ignored
`build/` directory and are never committed.
