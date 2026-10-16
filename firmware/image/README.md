# Image recipe

From the repository root, build the four component outputs and run:

```sh
scripts/build-image.sh /absolute/path/to/SNOWSKY_DISC_update_20260909_v257.zip
```

The Docker wrapper runs **only** `recipe.py`: verify the FiiO zip, extract and
verify diskOS's V2.57 stock rootfs pin, run diskOS `build_image(public,
no_ota=True)` with our payload lookup/edit/validation extension, then independently
export both filesystems and emit the complete delta/hash/size manifest.
It never imports the flasher or accesses USB. Output is in `build/image/`.

`recipe.py` is also the portable installer's native host builder. It reuses
upstream's case-sensitive macOS extraction and Windows pseudo-filesystem route.
The native service/helper, UI/artdec and S97/S99 inputs all come from this
checkout or its released matching component set. `/etc/diskos_manifest` pins
our UI, while `/opt/disc-spotify-resident/manifest.json` records the full set.
The old upstream UI/artdec are deliberately absent.

`upstream/` contains unchanged selected diskOS 1.2.1 source/payload at the exact commit
and per-file hashes in `UPSTREAM.json`. Extra upstream sources/licenses/build
recipes travel with it so the boot helpers and host tools can be rebuilt. Host
squashfs/USB tools and complete corresponding source are brought in from pinned
official release archives during `scripts/package-release.sh`, never from a
private development venv. See docs/RELEASING.md for license and acceptance gates.
