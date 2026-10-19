# Supporting other diskOS flavors

Can DISC Spotify run on diskOS flavors other than the one we forked, such as **diskOS Disco!**? This page lists what
exists, how tightly we are coupled today, and how to support several flavors without much effort.

**Short answer: not easily today.** The native service, audio helper, IPC contract and S99 boot script don't depend
on any flavor. The UI is the problem. It is a hard fork of the diskOS 1.2.0 UI, with the Spotify hooks spread through
`main.c`, `home.c`, `ui.c` and `apps.c`, and Disco rewrote exactly those files. A dry run applies only 34 of our 61
hook hunks to Disco 2.5.4. A one-off Disco build would take about a week. Recommendation: **Option B**. Split the
Spotify UI into a module with a small hook seam, and keep a short hook patch per flavor. Also offer the seam upstream
in a vendor-neutral form (Option C).

Researched 2026-10-19 from fresh clones of `b0hemia/diskos` (v1.2.1, `4cd4a600`; `main` is the same commit) and
`zmd22/diskos-disco` (`881ca5a`, Disco 2.5.4), plus the GitHub API. The checkouts in
`~/Documents/Research/snowsky-disc-2026-10-07/` are older: diskOS v1.2.0 (`0edcfba`) and Disco about 1.1 (`53d8552`).
No device was touched.

---

## 1. Flavors that exist

| | **diskOS** (upstream) | **diskOS Disco!** | **diskOS v1.3-custom** |
|---|---|---|---|
| Repo | `b0hemia/diskos` | `zmd22/diskos-disco` (standalone repo, not a GitHub fork) | `IniGisah/diskos`, branch `release/v1.3-custom` |
| Latest | 1.2.1 (2026-10-14) | 2.5.4 (2026-10-19) | v1.3-custom (2026-10-15) |
| Cadence | 7 releases since 2026-08-26, about one every 1 to 2 weeks | **25 releases in 13 days**, often 2 or 3 a day | 1 release; 42 commits ahead of upstream `main` |
| Popularity | 75 stars, 16 forks, active issues and PRs (29 total) | 17 stars; 13 issues, all but one fixed within a day | 0 stars |
| Code base | — | Upstream **1.2.0** plus its own fixes. Its "based on diskOS 1.2.4" is the fork's own counter (`DISKOS_VERSION "1.2.4"` is internal only). It has not merged 1.2.1: its installer lacks 1.2.1's `buildfs`, `pseudofs`, `readiness` and `windows_usb` modules. | Upstream 1.2.1, merged |
| FiiO stock base | V2.09, V2.28, V2.40, V2.57 | **V2.57 only** | Same as upstream |
| UI and theming | 8 themes (halo is the default); Home, Now Playing, Up Next, lyrics, cover flow, Quick Settings | A different UX: the album cover is the interface, a **navigation circle** slides out of the right rim, glass panels, an edge-swipe back gesture. Themes: Disco, Ring, Braun, Null, Squash, plus upstream's Stone. Immersive circular seek and volume. | Upstream look. Adds USB DAC host-mode output, Mode Lockdown, BT AVRCP, sleep and wake changes, queue history, battery history |
| Extra features | Last.fm, weather, `/usr/data/apps` launcher, in-app Wi-Fi updates signed with b0hemia's release key | **MA Sendspin** (Music Assistant player over a loopback AirPlay sender), an **AirPlay** working mode (mode 5, stock mode `0x0A`), apps through `/usr/data/apps` with a richer `app.conf` (icon, tagline, about), SD-card updates signed with **owner-generated** keys | Its own OTA key tooling |
| UI size vs upstream 1.2.1 | — | 294 files changed, +13.7k/−16.6k lines, 153 new files | 73 files changed |
| Licenses | Installer, scripts and docs MIT; `ui/` GPL-3.0-or-later | Same (MIT plus GPL-3.0-or-later UI) | Same |
| LVGL | 9.2.2, unmodified | 9.2.2 with one local patch (`lv_obj_create_count` in `lv_obj_class.c`) | 9.2.2 |

The other forks matter less. `zmd22/diskos` (branch `ui-fork`) is Disco's predecessor and has been superseded.
`hzsp/diskos` is 2 commits ahead. The other 12 forks are identical to upstream or behind it.

What every flavor shares: the diskOS installer and boot chain (`S96diskos_select`, `diskos-launch`,
`diskos-selected`, `diskos-debug.sh` and `diskos-rmguard` are **byte-identical** in diskOS 1.2.1 and Disco 2.5.4),
the stock `mq_player` audio engine, the `/usr/data/apps` launcher convention, and LVGL 9.2.2. They differ in
`mq_ui`, `diskos-artdec`, `S97diskos_install` and their update channels.

---

## 2. How tightly we are coupled

### `ui/`: a full copy of the diskOS 1.2.0 UI with our overlay

- `ui/` is not a git checkout and has no recorded upstream UI commit. Diffs against the checkouts show it is
  **diskOS 1.2.0's UI** (`ui/version.h` says `1.2.0`) plus our changes. `ui/lvgl/` is byte-identical to upstream
  (LVGL 9.2.2).
- **Inconsistency to fix regardless of flavors:** `firmware/image/upstream/UPSTREAM.json` and the image manifest pin
  diskOS **1.2.1** (`4cd4a600`) for the installer, boot scripts and payload. So the shipped image combines the 1.2.1
  boot chain with a **1.2.0 UI**. It is missing 1.2.1's UI fixes (Opus, old-tag decoding, Wi-Fi and wake fixes, and
  more: 80 files, +15.8k/−1.8k lines).
- **Files we added** (about 5,055 lines): `spotify.c/.h`, `spotify_ipc.c/.h`, `catalog_ipc.c/.h`,
  `spotify_catalog.c/.h`, `spotify_art.c/.h`, `spotify_keyboard.c/.h`, `spotify_json.h`, `spotify_paths.h`,
  `spotify_brand_icon.h`, `local_handoff.c/.h`, `spotify/*.c` (8 parts), `tests/spotify/`, `qualification-inputs/`.
- **Upstream files we edited**: 15 files, +410/−42 lines, **61 hunks**.

| Upstream file | Δ lines | What the hook does |
|---|---|---|
| `main.c` | +182/−23 | Local-play handoff gates in 6 play entry points (`ui_play_list_ex`, `ui_play_playlist`, `ui_queue_jump`, `ui_play_book`, `ui_play_plan`, `ui_set_source_mode`), `ui_local_intent_run`, audio-route refusals while Spotify owns audio, V2.40 local-init deferral while `disc-audio` runs, the receiver-identity metadata loop and the Home now-playing source, the scrub gesture, the seek refusal, and the scroller switch |
| `art.c` / `art.h` | +93 | `art_make_spotify` decode child |
| `tools/diskos_artdec.c` | +64 | `spotify64/300/360` decode modes |
| `ipc.c` | +23 | `a715` volume reply parser |
| `apps.c` | +8/−5 | Spotify launcher tile |
| `home.c` | +5/−2 | The Home card opens Spotify; play/pause routing |
| `ui.c` | +5 | `ui_transport_command` → `spotify_transport` |
| `modes.c` | +10/−2 | `out_switch` refusal; source switch pending behind the Spotify Stop |
| `screens.h`, `screenmgr.c` | +9 | `SCR_SPOTIFY` registration and visibility |
| `theme.c` / `theme.h` | +5/−3 | Montserrat 22 to 28 in `theme_font_base` |
| `Makefile`, `lv_conf.h` | +6/−4 | Sources; `LV_LABEL_WAIT_CHAR_COUNT` |

**The Spotify screens themselves port easily.** They use their own Spotify palette rather than diskOS theme roles
(see [SPOTIFY-UI.md](SPOTIFY-UI.md)) and draw directly with LVGL. Outside LVGL they call only 12 host functions:
`screen_show`, `screen_back`, `ui_on`, `ui_text_font`, `theme_font_base`, `theme_font_size`, `theme_color_from_rgb`,
`theme_screen_solid`, `home_set_now_playing`, `home_set_art_src`, `home_set_backdrop`, `art_bmp_valid`. All 12 exist
in diskOS 1.2.1 and Disco 2.5.4. They also call 9 symbols that *we* added inside upstream files (`art_make_spotify`,
`art_spotify_gen`, `art_spotify_cancel`, `ui_local_intent_run`, `ui_local_audio_playing`, `ui_local_pause`,
`ui_spotify_source_ok`, `ui_stock_now_playing_resync`, `modes_spotify_source_cancel`). All 8 required Montserrat
sizes are enabled in every flavor's `lv_conf.h`.

**The integration hooks are what break.** In a dry run (`patch --dry-run -F2`, temporary copies), our 15-file patch
against 1.2.0 applies as follows:

| Target | Hunks applied | Rejected |
|---|---|---|
| diskOS 1.2.1 | 51 / 61 | 10: `main.c` 6, `Makefile` 2 (one long `APP_SRCS` line), `theme.c` 1 (rewritten as a `switch`), `ipc.c` 1 |
| Disco 2.5.4 | 34 / 61 | 27: `apps.c` 4/4, `home.c` 3/3, `ui.c` 2/2, `main.c` 9/28, `screens.h` 2/3, `Makefile` 2/3, `diskos_artdec.c` 2/3, `modes.c` 1/4, `screenmgr.c` 1/4, plus a partial `art.c` mismatch |

Disco's rejects are structural, not just context drift. Home became the Music screen, with a home file per theme
(`disco_home.c`, `braun_home.c`, `null_theme.c`, and so on). Navigation is the nav circle (`DISCO_NAV_*`) and the app
shelf (`menu_apps.c`, `appshelf.c`). The screen enum grew from 34 to 47 entries.

Disco also already has the same seam we need, hard-coded for Music Assistant: `ma_controls()` in
`ui_transport_command`, `ma_seek()` in the seek path, `ma_playing()` in `power_tick`, and `ma_mode_leaving()` in
`ui_set_source_mode`. A generic "external source" hook would serve both projects.

### `firmware/` and `installer/`: bound to the diskOS 1.2.1 installer internals

- `firmware/image/recipe.py` imports the vendored diskOS 1.2.1 `diskos_installer` and monkey-patches private
  internals: `bundle.data`, `imagebuild.edit_image`, `imagebuild.validate_image`, `_edit_install`, `_validate_ui_elf`,
  `_fs_sha256`, `_export_archive` and `IMG_SIZE`. It pins the FiiO V2.57 zip SHA-256 and builds `public` with
  `no_ota=True`.
- `installer/disc_installer.py` drives upstream's `__main__` with `--no-ota` and the same patching.
  `installer/upstream-releases.json` pins the v1.2.1 release archives.
- Disco's installer is the 1.2.0-era code and **lacks** `edit_image`, `validate_image` and `_edit_install`, so the
  recipe cannot run against Disco's installer. It doesn't need to: Disco's boot payload is identical to 1.2.1's except
  for `S97diskos_install`, `mq_ui` and `diskos-artdec`. The diskOS 1.2.1 builder can stay the single base-image
  builder for every flavor, with only those three inputs swapped.

### `native/CONTRACT-v8.md`: works with any flavor

The contract is one-line JSON over `/usr/data/disc-spotify/catalog.sock` with same-UID peer checks. It never mentions
diskOS, `mq_ui`, themes or screens. `catalog_ipc.c` is plain C with no diskOS dependency. The native service and
helper depend on **the FiiO stock firmware**, not on the flavor:

- the stock AirPlay receiver at `127.0.0.1:5000`;
- `/player` mqueue mode 10;
- a receiver public key derived from the V2.57 `mq_player` binary.

Their only flavor-shaped default is the helper path `/opt/diskos/bin/disc-audio`.

### Boot scripts

- `S99disc_spotify` requires `/opt/diskos/bin/diskos-selected` and `/tmp/.diskos_ready`. Both come from the shared
  diskOS boot chain and are identical in Disco. It does not depend on the flavor.
- `S98disc_dev_ssh` (development images only) uses `/usr/project/diskos-debug.sh`, which is identical in Disco.
- `S97diskos_install` is upstream 1.2.1's S97 **plus a 23-line hook** after `ota_select` (the combined-update UI pin).
  Disco's S97 has diverged (new OTA logic such as `ota_new_flash` and transient-verify handling), but our hook patch
  applies to it without conflicts in a dry run. This has only been checked textually; the hook's behaviour inside
  Disco's OTA selection is untested.

### Updates

`firmware/update` hard-codes `COMPAT "disc-spotify-v2-fiio257-mipsel"`. Bundles carry `mq_ui`, which is specific to
each flavor, so supporting more than one flavor needs a flavor ID in `compat`. Otherwise a Disco device would accept
a diskOS-flavor UI. Each flavor's own UI-only update channel would overwrite our `mq_ui` with a build that has no
Spotify UI, so our images must keep it disabled. Today `no_ota=True` does this for upstream. Disco's
`DISKOS_FORK_OTA_ENABLED 0` turns off only upstream's Wi-Fi update path. Disco's SD-card update path stays live
whenever an owner key is baked into the image, so a Disco-flavor image must be built without one.

---

## 3. Conflicts a second flavor brings

- **The audio receiver is shared.** Disco's AirPlay working mode and MA Sendspin both drive the same stock AirPlay
  receiver as `disc-audio`. The handoff gates must treat "MA on" or "mode 5" as a conflict in both directions:
  turning on MA or AirPlay stops Spotify first, and Spotify refuses to start while either is active.
- **New output modes.** IniGisah's USB DAC host-mode output and Mode Lockdown add source and output states that our
  `out_switch` and `ui_set_source_mode` gates don't know about. It is unverified whether the AirPlay receiver path
  follows a USB DAC output.
- **Stock firmware bases.** Upstream supports four FiiO bases; we support only V2.57 (the zip pin and the receiver
  key). Disco is V2.57-only too, so this is not a blocker for Disco.
- **Circular display.** All UI integration work happens on a **physically circular 360×360 display**, and Disco's
  nav-circle tiles and rim controls sit close to the glass edge. Each new launcher entry or now-playing card still
  needs ≥8 px clearance for touch targets, ≥6 px for text, and targets of at least 36 px. It goes through the host
  geometry tests and the `circular-ui-reviewer` agent.

---

## 4. Options

Effort is in engineer-days for someone who knows this repo. It includes host tests and one device check by the
root session for each flavor.

### A. Rebased per-flavor UI forks (today's model, repeated for each flavor)

Keep a full `ui/` tree per flavor and rebase our 61 hunks onto each one.

- Initial: diskOS 1.2.1 takes **1–2 d** (10 rejects). Disco takes **5–8 d** (27 structural rejects, plus a nav-circle
  launcher, now-playing integration on each theme's home, MA/AirPlay exclusion and an artdec merge). IniGisah takes
  **2–3 d**.
- Ongoing: 0.5–1 d per upstream release per flavor. Disco ships several times a day, so we would have to pin and
  batch, at roughly 1 d per flavor per week. Every flavor duplicates about 200 UI files and 17 MB of LVGL.
- Verdict: the cost grows with flavors × releases. Not recommended.

### B. Flavor-independent add-on plus a Spotify UI module behind a narrow hook seam (recommended)

Ship native, helper, S99, the updater and a dedicated artwork decoder once. Compile one unchanged Spotify UI module
into each flavor's `mq_ui` through a small per-flavor hook patch. The module still has to be compiled into `mq_ui`:
the binary is static musl with no `dlopen`, and LVGL screens must run in-process.

One-time refactor, **4–6 d**:

1. **Artwork.** Move the Spotify decode modes into our own `disc-spotify-artdec` binary, shipped with native, and let
   `spotify_art.c` own its child process. This removes the `art.c`, `art.h` and `diskos_artdec.c` patches
   (about 157 lines).
2. **Fonts.** Reference `lv_font_montserrat_22..28` directly, which every flavor enables. This removes the `theme.c`
   and `theme.h` patches. Drop or locally emulate the `lv_conf.h` wait-char tweak.
3. **Logic out of `main.c`.** Move the helper-running probe, `ui_local_intent_run`, `rid_step` and the
   scrub-detection logic into the module (`local_handoff.c` is already separate). The `main.c` patch then shrinks
   from about 205 lines to one-line call sites.
4. **`spotify_host.h`.** Declare the 12 host functions plus the hook entry points:
   - `sp_hook_transport()`
   - `sp_hook_owns_audio()`
   - `sp_hook_gate_local(intent)`
   - `sp_hook_note_local_play()`
   - `sp_hook_home_source()` and `sp_hook_now_playing(...)`
   - `sp_hook_visibility(screen)`
   - `sp_hook_seek()`
   - `sp_hook_keep_awake()`
   - `sp_hook_volume_reply()`
5. **Layout.**
   - `ui-module/`: the flavor-independent Spotify code and its tests.
   - `flavors/<id>/`: one directory per flavor.
   - `scripts/build-ui.sh --flavor <id>`: fetches the pinned tag, checks the file hashes, overlays the module, applies
     the hook patch and builds.
6. **Tests.** Build host tests of the module alone. Add a per-flavor "hook present" check, using the same grep-guard
   pattern as `ui/tests/spotify/Makefile`. Add a CI job that applies each hook patch to the flavor's newest tag.

After the refactor:

- Per flavor, initial: diskOS 1.2.1 takes **1–2 d**. Disco takes **3–5 d** (launcher in the nav circle and app shelf,
  now-playing on Disco's Music screen across its themes, MA/AirPlay exclusion). IniGisah takes **1–2 d**.
- Ongoing: **1–3 h** per flavor release when the patch applies; CI catches drift. Plus a device check for each
  release we actually ship.

**Per-flavor surface** (everything else is shared):

| Path | Contents |
|---|---|
| `flavors/<id>/UPSTREAM.json` | Repo, tag, commit, per-file SHA-256 of the flavor's UI tree and S97 |
| `flavors/<id>/hooks.patch` | About 60–100 lines in `screens.h` (enum and scroller), `screenmgr.c` (root, create, visibility), `Makefile` (module sources), launcher (`apps.c`, or Disco's `menu_apps.c`/`appshelf.c`/nav), now-playing (`home.c`, or Disco's `disco_home.c` and the other theme homes), `ui.c` (transport), `modes.c` (output and source gate), `main.c` (about 12 one-line call sites: 6 play gates, route gates, seek, scrub, metadata, power), `ipc.c` (volume) |
| `flavors/<id>/host.c` | Shims only where the flavor renames one of the 12 host functions (none today) |
| `flavors/<id>/s97-hook.patch` | The 23-line combined-update hook, against that flavor's S97 |
| `flavors/<id>/flavor.json` | FiiO bases (V2.57), update `compat` suffix, About-screen string, which flavor update channel to disable |

**Shared across flavors:**

- `ui-module/`;
- `native/`, `helper/`, `disc-spotify-artdec`;
- `firmware/init/S99disc_spotify`, `S98disc_dev_ssh`;
- `firmware/update/` (with `compat = …-<flavor>`);
- `firmware/image/recipe.py` (gains `--flavor`, which swaps `mq_ui` and S97; the base builder stays diskOS 1.2.1's);
- `installer/` (gains `--flavor`);
- `native/CONTRACT-v8.md`.

### C. Upstream a hook into diskOS

Propose the seam from B to b0hemia as a **vendor-neutral "external audio source" API**: own audio, transport,
local-play gate, now-playing provider, keep-awake, plus an extra-screen registration. Disco's MA Sendspin is a second
consumer of the same API, which makes the case stronger.

- Effort: **3–5 d** for the PR, plus review time, which is unknown. Upstream merged community PR #19 (Opus) in about
  a week; #16 (USB DAC) has been open for 2 weeks.
- Benefit: flavors that merge upstream (IniGisah does; Disco did up to 1.2.0) inherit the call sites, and our
  per-flavor patch shrinks to adding the module to the `Makefile`. We would still build `mq_ui` per flavor.
- Limits: it doesn't help Disco until Disco adopts it. Disco's maintainer is very responsive, so offer the same seam
  there directly. Upstreaming the Spotify module itself is unlikely to be accepted: it brings Spotify/librespot terms
  risk, branding, a 12 MB native binary, and maintainer scope. Don't plan on it.

### D. Standalone `/usr/data/apps` app (no `mq_ui` changes at all)

A separate full-screen LVGL binary, launched by every flavor's app launcher (upstream and Disco both support
`app.conf`). It would be installed over Debug-Mode SSH, the way Disc Shelf is.

- Effort: **5–8 d**. The app needs its own fbdev and touch shell and a Vol-Up escape, and it would start and stop
  native itself.
- Downsides: no Home card or transport in the host UI. The host UI doesn't know Spotify holds the AirPlay receiver,
  so the two can collide. It needs a root service run from writable `/usr/data`, which weakens S99's model of
  root-owned rootfs executables with inode checks. There is no autostart without a rootfs change.
- Use: a possible later "try it without reflashing" path, not the main route.

---

## 5. Recommendation

Do **B**, and offer the seam upstream (**C**) as soon as it exists. Don't take on per-flavor forks (A). Keep D as an
optional preview path.

1. **Rebase `ui/` onto diskOS 1.2.1** (1–2 d) so the UI matches the 1.2.1 boot chain we already ship. Record the
   upstream UI commit and file hashes, as `UPSTREAM.json` already does for the payload.
2. **Seam refactor** (4–6 d): `ui-module/`, `spotify_host.h`, `disc-spotify-artdec`, `flavors/diskos/`, a CI apply
   check, and a flavor-tagged update `compat`.
3. **Disco flavor** (3–5 d), pinned to one Disco release (2.5.4 today) and updated in batches rather than on every
   release. Spotify, MA Sendspin and Disco's AirPlay mode must exclude each other. Disco's SD-card UI updates stay
   disabled in our image; we deliver updates through our combined updater.
4. Open the vendor-neutral seam PR upstream and offer it to Disco.

That is about **9–13 engineer-days** to support both diskOS and Disco. After that, each new flavor is about 1–5 days
and each flavor release is usually a few hours.

## Open questions

- Whether our S97 hook behaves correctly inside Disco's newer OTA selection. The patch applies without conflicts, but
  its behaviour is unverified.
- Whether the stock receiver and our helper behave cleanly when Disco's AirPlay mode or MA was active earlier in the
  same boot.
- Whether IniGisah's USB DAC host-mode output carries AirPlay-receiver audio.
- Which flavors users actually want. Disco is the only one with real traction and a distinct UX; the IniGisah fork is
  small.
