# Working on Riffnook

Riffnook is an unofficial Spotify client for the SNOWSKY DISC. Read [README.md](README.md) for the component map and
[docs/ROADMAP.md](docs/ROADMAP.md) for the plan. Every open item is a GitHub issue.

## Hard rules

- **The display is PHYSICALLY CIRCULAR 360×360, NOT SQUARE.** Anything outside the inscribed circle is invisible.
  Touch targets need ≥8 px clearance from the glass edge, text ≥6 px, targets ≥36 px. Every UI brief and review must
  say this. UI changes go through the host geometry tests and the `circular-ui-reviewer` agent (`.claude/agents/`).
- **Never commit or write into Markdown:**
  - credentials, Pair codes, OTPs, cookies, tokens, keys, the vault, or account contents;
  - FiiO firmware, extracted filesystems, built images or device captures.
- Private signing keys live outside the repo (`~/.config/disc-spotify/signing/`). Never ship a base image that trusts
  the development key.
- `DISC_DEV_SSH=1` (Debug SSH always on with a fixed password) is for our own test device only. Never publish an
  image or installer built with it.
- Child agents do not touch the device. The coordinating (root) session owns SSH, flashing and accounts, and records
  every device check in [docs/DEVICE-LOG.md](docs/DEVICE-LOG.md).
- Flash only when the user has asked for it. Recovery is diskOS's restore-to-stock / mask-ROM flow. Do not touch the
  SD card or drivers, and do not enumerate unrelated hardware.
- Don't toggle the user's Liked songs or change their library unless a test needs it, and undo it afterwards.
- **Naming.** The public product name is **Riffnook** (owner decision, 20 October 2026; formerly SpotiDisc). The user-facing name comes only from `ui/product.h` (`PRODUCT_NAME`) and `installer/product.py`. Say
  "Spotify" only for the Spotify service or account. Never draw the Spotify logo. Internal identifiers keep the legacy
  `disc-spotify` prefix (paths, socket, init scripts, env vars, binaries, protocol fields): don't rename them.

## Device facts that bite

| Fact | What it means for you |
|---|---|
| Ingenic X2000, MIPS32r2 | No 64-bit atomics: `AtomicI64`/`AtomicU64` compile on the host and fail on MIPS. Use `Mutex<i64>` or 32-bit atomics. |
| 128 MiB RAM | `/tmp` is tmpfs and shares that RAM. Clean up staged files, because a forgotten stage can push the system into OOM. |
| 69 MB `/usr/data` UBIFS | Updates staged on the device can't fit (#59). |
| No RTC | The clock reads 2020-03-01 until NTP syncs, about 25 s after Wi-Fi. TLS fails until then, so code must expect clock steps. |
| Wi-Fi drop | During a drop, the route and carrier stay up; only `/sys/class/net/wlan0/operstate` changes. |

## Making a change

1. **Pick the issue** and read the relevant page: [SPOTIFY-UI.md](docs/SPOTIFY-UI.md) for UI and
   [native/CONTRACT-v8.md](native/CONTRACT-v8.md) for the UI↔native protocol.
2. **Branch** (or work in a worktree). Keep one owner per coherent patch and give reviewers a disjoint scope.
3. **Protocol changes:**
   - Update `native/CONTRACT-v8.md` first and bump the minor version.
   - Advertise new commands in INFO `capabilities` so an older UI and a newer native (or the reverse) still work.
   - Add fixtures on both sides: `native/**/tests`, `ui/tests/spotify/catalog_parse_test.c`.
4. **Ownership:** Codex handles native, helper and firmware work; Opus handles UI work. Each brief states the device
   facts above that apply.
5. **Test the smallest thing first:**
   ```sh
   make -C ui/tests/spotify all OUT=$PWD/build/ui-tests -j8   # UI: parsers + every scene vs the round glass, then all
                                                              # of it again under ASan/UBSan with an snprintf-overlap
                                                              # check (also alone: the `sanitize` target)
   python3 scripts/render-ui.py                               # PNG contact sheets to look at
   scripts/test-native.sh                                     # native host tests (Docker)
   scripts/build-native.sh && scripts/build-ui.sh             # MIPS builds: catches MIPS-only failures
   python3 -m unittest discover -s firmware/tests -v
   python3 -m unittest discover -s installer/tests -v
   ```
6. **Review once:** run one independent review of the diff, tests and invocation together. Re-review only logic that
   changed materially.
7. **Device check** (root session only):
   - UI: `tools/device/deploy-ui.sh` hot-replaces it.
   - Native: `tools/device/run-native.sh` runs it from RAM.
   - Check by screenshot and tap over SSH, and judge audio by microphone (`tools/device/listen.py`), not PCM counters.
   - Add a row to `docs/DEVICE-LOG.md`: what changed, the build hash, and what was seen.
   - Host tests alone never count as device proof.
8. **Merge** to `main` with a message that says what the user will notice. Close or update the issue.

## Bug reports

Reproduce on the host first (a fixture or a scene) when possible, then on the device. Put the failing case in a test
before fixing. For device-only bugs, note in the log the build hashes, uptime, and the `catctl` status line.

## Releases

Follow [docs/RELEASING.md](docs/RELEASING.md):
- bump `firmware/VERSION` with the full component set;
- sign with the production key;
- users build the image locally from their own FiiO zip.

Licensing obligations and naming rules are in [docs/LICENSING.md](docs/LICENSING.md). Spotify developer-terms and
scale constraints are in [docs/PRODUCTION-SPOTIFY.md](docs/PRODUCTION-SPOTIFY.md).
