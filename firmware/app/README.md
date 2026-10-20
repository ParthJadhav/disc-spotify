# SpotiDisc runtime for firmware maintainers

This builds the shared player/audio runtime as a rootfs overlay. It does not
replace `mq_ui`, flash hardware, fetch FiiO files, or enable Debug SSH.
The separately compiled UI integration must be included by the host firmware.
Artwork is installed as `disc-spotify-artdec`; the host firmware's
`diskos-artdec` remains its own component.

```sh
# Build native, helper and UI/artdec first; commit the matching source.
python3 firmware/app/package.py \
  --contract firmware/app/disco.json \
  --output dist/spotidisc-disco-runtime.tar
```

The output is an **unsigned firmware-build input**, not an end-user update.
It includes the three binaries, S99 supervisor, UI environment assignments,
per-file hashes, notices and a committed corresponding-source archive.
The packaging code, supervisor, validator, notices and selected host JSON must
be committed inside this repository. Packaging refuses uncommitted source and
checks these inputs against both the pinned commit and the final archive,
including Git export rules that could omit or transform them.
The firmware release builder must verify the binaries were built from that
source, audit the resulting image, and use its normal signing/recovery workflow.
Do not publish a development image or any FiiO-derived image.

To integrate into another FiiO V2.57 firmware, copy a host JSON and specify:

| Field | Host responsibility |
|---|---|
| `id` | Stable firmware identifier |
| `base` | `fiio-disc-v2.57`; other audio platforms require a port |
| `bin_dir` | Root-owned immutable binary directory under `/opt` |
| `selected` | Executable returning zero only when this host UI is selected |
| `ready` | Root-created boot-local marker after the stock player/UI queues are ready |

Apply `rootfs/` in the firmware build, source the profile fragment before
starting its UI, and dispatch S99 `start`/`stop` with the host lifecycle.
Use a single SpotiDisc supervisor. The host supplies `/run` as tmpfs, the stock
BusyBox applets, `/player` and `/ui` message queues, root user, and the V2.57
stock receiver. The existing supervisor retains its ownership checks,
bounded logs, restart behavior and queue mounting. It uses the fixed packaged
binary paths and deliberately ignores the combined-update selection from our
original firmware; mixing UI update channels would otherwise replace a
different flavor's UI.

The UI adapter must coordinate audio ownership with local music and every
other receiver user (including Disco Music Assistant/Sendspin and AirPlay).
An arbitrary firmware cannot gain that coordination by copying these files
alone. See [the integration guide](../../docs/INTEGRATING.md).

Both diskOS and Disco contracts use their common boot readiness interface.
This fact does not qualify a new flavor's UI or its hardware behavior.
Host packaging tests use synthetic ELF files and execute no target binaries.
