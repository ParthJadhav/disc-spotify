# Installer platforms after the macOS preview

Design only. No Windows flashing, Linux AppImage, WASM image builder or browser
flasher is implemented by this change. The arm64 macOS app is phase 1 of #31;
host tests do not qualify NAND writes, restoration, saved-login reboot or
Gatekeeper. Never redistribute FiiO firmware, extracted rootfs or generated
images. Users supply the pinned V2.57 zip or fetch it directly from FiiO.

## Shared contract

Keep `installer/product.py` as the product/disclaimer authority. Reuse the
controller and upstream service/CLI rather than creating another writer.
Every platform must preserve hash-checked official zip and stock rootfs,
complete component manifest, stock metadata/delta audit, full-base compatibility
check, writer/SPL pins, explicit per-run confirmation, versioned stock backups,
verified write/readback and the UNKNOWN recovery interval. Refuse multiple
connected targets. Restoration preserves userdata and credentials; explain
sign-out before restore. No auto-retry after an uncertain write.

## Windows: qualify upstream before enabling

diskOS 1.2.1 intentionally disables public source-runtime install and restore
on Windows. Retain that gate and never set `DISKOS_WINDOWS_DEV_FLASH` or pass
`--windows-dev-flash` to make a product release work. Native image construction
alone does not demonstrate flashing support. Start with upstream's
`build/windows-qualification.md`, `build/WINDOWS_FROZEN_DEPENDENCIES.md`,
`windows_usb.py`, `flash_child.py` and the pinned Windows release/tool manifest.

Use a native x64 frozen Python/Tk app with the pinned libusb DLL, squashfs
tools/MSYS runtime closure and isolated supervised flash child. Keep complete
corresponding source, authenticated runtime source signatures, licenses and
relinkable adjacent DLLs. Make packaging reject an unqualified build capability.
Port the guided controller only after upstream supplies a qualified public
entry path; don't treat `sys.frozen` as permission to bypass that decision.

Driver setup must be a separate, clearly consented step using upstream's
`setup-driver` / `bind_winusb` helper. Inventory only the exact target and show
the selected USB hardware ID and proposed change before elevation. Bind WinUSB
only to the Ingenic mask-ROM interface, never the normal storage/audio device,
SD card or unrelated USB hardware. Test existing driver conflicts, cancelled
UAC, non-admin users, multiple players, unplug/replug and return to normal mode.
WinUSB can install automatically when firmware advertises Microsoft's matching
OS descriptors; we cannot assume the immutable Ingenic boot ROM does so.
Otherwise a supported binding/INF path is needed.
([Microsoft WinUSB device documentation](https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/automatic-installation-of-winusb))

Authenticode-sign/timestamp the app, installer and elevated helper with an
appropriate organization code-signing identity. A custom driver package has
separate catalog/signing and Microsoft dashboard requirements; application
Authenticode signing does not satisfy those. Prefer the in-box WinUSB kernel
driver and a supported signed binding mechanism. Confirm current Microsoft
requirements when implementing that package.
([Microsoft driver signing requirements](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/code-signing-reqs))

Release only after upstream's exact enabled-package qualification passes on
clean supported Windows versions: driver install/uninstall, native transfer
timing, child death/parent death, timeout/short transfer, refusal before write,
stock restore and independent readback. Hardware tests require a separately
authorized device session. Until then direct Windows users to macOS/Linux.

## Linux AppImage

Freeze the same Tk/controller and portable release for x86_64 in an AppDir;
include Python, Tcl/Tk, Crypto, PyUSB, private libusb and pinned native tools.
Build against the oldest supported glibc and qualify newer distributions;
PyInstaller alone does not make glibc portable. Pin the AppImage runtime/build
tool and record its hash, licenses, source and dependency inventory. Keep
corresponding source and notices available without executing the AppImage.

Add AppRun and a desktop entry/icon, preserve executable modes/private library
lookup, and offer extract-and-run when FUSE is unavailable. Test Wayland/X11,
fonts/Tk, writable scratch space and diskOS's machine-wide lock. The official
AppImage guidance describes the AppDir/AppRun layout and deployment strategy.
([AppImage packaging guide](https://docs.appimage.org/packaging-guide/overview.html))

USB permissions remain an OS step: offer the exact bundled udev rule with
instructions to install/reload it, without elevating the whole GUI or silently
changing drivers. Handle permission denied with a clear reconnect action.
Keep the public build/restore path gated on upstream eligibility. Test an
unprivileged fresh distro installation, no system Python/libusb, AppImage
extraction, two concurrent installers and the actual restore flow separately.

## Browser WebUSB + WASM assessment (#31)

**Feasible research direction, not a qualified flasher.** Chrome exposes
vendor control transfers and bulk transfers, matching the transport primitives
in `src/usbboot/usbboot.c` (interface 0, vendor requests, bulk IN/OUT). A page
must run in a secure context and request device permission from a user gesture;
on Windows WinUSB binding is still needed, and Linux permissions still apply.
Browser permission is not a NAND-write confirmation. Validate descriptors,
interface/endpoint access and any re-enumeration against the actual boot ROM
and RAM writer; permission and interface ownership may need to be reacquired.
These are inferences from the native protocol, not hardware observations.
([Chrome WebUSB guide](https://developer.chrome.com/docs/capabilities/usb))

The USB port needs a faithful JS/WASM implementation of stage1 upload, CPU
control requests, SPL/DRAM addresses, flash plan/catalogue, poison and DONE
markers, bounded chunk transfers, capacity checks, base verdict interpretation,
timeouts and independent readback. Browser APIs do not provide libusb's exact
timeout/supervision semantics. A timed-out Promise may leave a transfer in
flight; never simply retry or reset after the writer may have started. Closing
the tab, browser crash, sleep, permission revocation and competing native apps
need explicit recovery behavior. Browser locks cannot enforce the existing
machine-wide native lock across all processes. A native helper is the fallback
if those safety properties cannot be preserved.

Squashfs repacking in WASM is technically plausible: compile the pinned
squashfs-tools plus LZO and firmware decryption into an Emscripten worker.
Avoid extracting into a browser filesystem that loses Linux ownership, setuid,
symlinks, hardlinks, xattrs and case distinctions. Reuse the inode/pseudo-file
approach already used for Windows, and reproduce the complete stock-delta audit
and independent extraction validation before offering a write. Test output
semantics against the native recipe, including the exact padded partition size;
timestamps need not be byte-identical.

Memory/storage is a primary feasibility test. A compressed rootfs (~80.6 MB),
100.7 MB padded image, expanded tree and duplicated buffers can consume far more
than their input sizes. Emscripten MEMFS is memory-backed; WORKERFS can expose a
user-selected File/Blob read-only without copying it all, but writable output
and repacking need a separate design. Prototype bounded streaming/OPFS storage
and benchmark peak memory/time on modest laptops; don't infer desktop-C memory
behavior from small WASM demos.
([Emscripten filesystem API](https://emscripten.org/docs/api_reference/Filesystem-API.html))

First milestone: **build-only** in a worker, user-selected official zip,
pinned zip/stock hashes, synthetic metadata fixtures and full independent audit.
Direct official download needs FiiO's CORS support, which is unverified; do not
proxy FiiO firmware through our servers. Ship only our code/components and
permitted upstream tools. Keep generated firmware local. Use a strict CSP,
immutable versioned assets, no analytics or third-party scripts in the flashing
origin, and bind approval to the audited image hash to limit supply-chain risk.

Second milestone: mock USB traces proving every failure/refusal and versioned
backup transaction. Persist and verify the recovery stock image locally before
launching the writer, survive quota/storage failures and provide an explicit
download/export of recovery material. Browser storage eviction/private browsing
cannot silently remove the only recovery copy. Then, only with separate device
authorization, prove the protocol against known-native traces and qualify each
host/browser/driver combination. Keep the signed native app as the supported
installer until these gates have evidence.
