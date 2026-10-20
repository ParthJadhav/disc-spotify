# Supporting diskOS flavors

The portable source integration is implemented for **diskOS 1.2.1** and
**diskOS Disco! 2.5.9**, targeting **FiiO V2.57**. Each compiles the shared
SpotiDisc UI into its own pinned host UI. The repository's existing `ui/` host
is still diskOS 1.2.0; it is not silently rebased or substituted for Disco.
Use [INTEGRATING.md](INTEGRATING.md) for the executable preparation, build, and
runtime packaging commands.

## Pins and support matrix

Upstream source and GitHub commit metadata were checked on 2026-10-20. The
2026-10-19 research checkout at Disco `881ca5a` (2.5.4) is no longer current.
The older research clone at `53d8552` is not an adapter input.

| Host | Pinned source | Adapter | Release qualification |
|---|---|---|---|
| diskOS 1.2.1 | [`4cd4a60003944b0cf4e8e5fb9feac2d07ea87df9`](https://github.com/b0hemia/diskos/commit/4cd4a60003944b0cf4e8e5fb9feac2d07ea87df9) | `integrations/flavors/diskos` | Source-build integration; no device proof |
| Disco 2.5.9 | [`1b4665f01f6b7c12a083b3e8a55b7bfcc514b55b`](https://github.com/zmd22/diskos-disco/commit/1b4665f01f6b7c12a083b3e8a55b7bfcc514b55b) | `integrations/flavors/disco` | Source-build integration; no device proof |
| IniGisah v1.3-custom | No integration pin | Not implemented | USB output/source additions need their own port |
| Other stock/third-party firmware | None | Runtime contract is a starting point only | No universal binary compatibility claim |

The exact preimages, postimages, patch hash, runtime contract, and compatibility
ID are in each `flavor.json`. A moved tag or newer upstream commit is rejected;
there is no best-effort/fuzzy application. `scripts/prepare-integration.py`
creates a separate source tree and small source overlay tar. The build command
produces the host's `mq_ui`, a dedicated `disc-spotify-artdec`, and an artifact
receipt after static ELF verification.

Validation on 2026-10-20: both pinned hosts cross-compiled `mq_ui` and the
dedicated decoder; all four outputs passed static MIPS32r2/O32/NaN2008 soft-float
ELF checks. The 14 integration fixtures passed. Independent correctness review
and a targeted re-review of the ownership fixes found no outstanding findings.
Actual-flavor host renders subsequently found and repaired a missing diskOS
launcher tile, Disco theme passes restyling the module, and Null's drawer
covering its controls. The updated hooks pass 23 theme/font cases for navigation,
styling isolation and drawer visibility. Final r7 renders pass 4,389 assertions using radial hit-area
clearance, and both final MIPS builds pass. Historical chord-based margins are superseded.
See [flavor UI validation](research/flavor-ui-validation.md). These are host
checks, not device qualification.

## What is integrated

| Surface | diskOS 1.2.1 | Disco 2.5.9 |
|---|---|---|
| Shared catalog/player screens and IPC | Same exported module | Same exported module |
| Entry point | Built-in Apps tile | Built-in Apps list and app shelf entry, pinnable using host UI |
| Screen lifecycle, back, scrolling, scrubbing | Exact hooks | Exact hooks around Disco navigation |
| Transport, local-play handoff, source/output gates | Existing module ownership and Stop-and-settle flow | Same flow plus MA/AirPlay exclusion |
| Home metadata/artwork | Shared Home setters and receiver identity guard | Shared Home setters used by the host themes and receiver identity guard |
| Font sizes | Adds missing 26px base mapping | Extends base mapping through 28px |
| Artwork decoder | Separate SpotiDisc binary | Separate SpotiDisc binary; Disco's in-process decoder stays unchanged |
| Sleep and idle power | Module visibility and playback state | Module visibility and playback state alongside MA |
| Runtime packaging | `firmware/app/diskos.json` | `firmware/app/disco.json` |
| Combined updater, installer image recipe, S97 | Not changed | Not changed |

This is a compiled in-process integration. The UI is static musl/LVGL; a dynamic
plugin cannot add these screens or coordinate the stock player. The adapters
carry source hook patches, not copied firmware trees or complete host UI forks.
The common module is copied unchanged from `ui/` at preparation time, so its
working-tree fixes are included and recorded by hash. A tiny wrapper under
`integrations/host` exposes the module's existing ownership verdict.

Disco has additional native receiver users. The adapter checks all MA states,
including its terminating child and a helper surviving UI exec, before
SpotiDisc can acquire audio. MA and
AirPlay admission also require a known native-free verdict, or a completed
SpotiDisc Stop handoff. Merely clearing the MA toggle, sending Stop, or losing
a native socket does not prove release. This still requires hardware testing
across boot, UI restart, receiver restore, and transitions in both directions.

## Trust, updates, and remaining qualification

The new path consumes root's shared runtime overlay; it does not alter native,
shipping S99 semantics, firmware installers, or update verification. FiiO V2.57
remains mandatory. Readiness uses the host's selected UI and ready marker, plus
its UI/player readiness verdict. The decoder has a unique destination and does
not replace host artwork support.

A host release must retain signature verification and prevent its normal
UI-only updates from overwriting the integrated UI. Disco's owner-signed
SD-card updates are distinct from upstream Wi-Fi OTA, so the host image builder
must handle both channels deliberately. Do not disable trust verification or
ship an unsigned replacement path to accommodate the adapter. The new flavor
compatibility IDs do not themselves add flavor support to the old updater.

Before release: circular rendering/geometry review for both launchers and all
relevant themes; real local/SpotiDisc/MA/AirPlay transitions; startup and native
restore; suspend/wake; artwork cancellation; and host image/update audit.
The screen is **physically circular 360×360**, with 8 px touch-target clearance,
6 px text clearance, and targets at least 36 px. Host tests and MIPS compilation
provide no physical playback or flash-safety evidence.

[Issue 60](https://github.com/ParthJadhav/disc-spotify/issues/60) originally
proposed rebasing the existing UI and then splitting a module. The implemented
path instead builds the unchanged SpotiDisc module over each pinned newer host
without rebasing the working UI tree. It provides the diskOS 1.2.1 alignment
build and a real Disco adapter while keeping the shipping image recipe unchanged.
