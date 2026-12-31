# Source and license boundaries

## microSD preview

The app uses the [DISC SDK](https://github.com/GoldMinerFangFish/snowsky_disc_third_party_application/tree/f07d73cf53cc8dfded18adace614bf0d843d3d6a).
Only the standalone MIT audio worker links the unmodified vendor hardware library
and tinyalsa. Their licenses and redistribution notices are in the ZIP under `notices/`.
The GPL UI runs in its own process. No FiiO firmware or cross compiler is distributed.

## Production native/helper import (2026-10-16)

`native/third_party/librespot` contains the six compiled librespot 0.8.0 crates
under MIT, with their license and original source notices. The modified files
and upstream comparison hashes are documented in `native/third_party/PATCHES.md`.
`native/third_party/symphonia-format-ogg` is modified MPL-2.0 source with its full
license. The Mozilla/curl CA data retains its MPL-2.0 provenance. `disc-trust`
and the service are MIT. `helper/` retains GPL-3.0-or-later bridge/control/C notices
and `helper/COPYING`; OpenSSL remains Apache-2.0. Each Cargo.lock pins the other
registry dependencies, whose upstream notices accompany crates.io sources.
Use [the dependency notice generator](scripts/notices/README.md) to collect
the native/helper Cargo reports and original supplemental notices. Its output
records unresolved generic-license fallbacks and excludes Rust/SDK, UI and
installer coverage; it does not replace the remaining release source inventory.
The receiver PEM is a derived **public** key; no FiiO executable, private key,
account state or firmware payload is included. Historical research paths below
describe that archive and are not additional build inputs for this repository.

## Historical research notices

The analysis-only browser prototype retains the official WPE WebKit 2.50.5
archive and selected source files with their upstream notices. A separate,
checksum-verified WPE 2.54.1 archive is retained for current-release analysis;
its full browser engine has not been built or included in firmware. The static kernel sandbox
audit retains Linux 4.4.94 source references and bubblewrap 0.13.0 source, with
their upstream GPL/LGPL notices. It also retains
Buildroot commit `1ab8f8ef5af5a170a1ecbea3209ca39afd49194c` as a GPL-2.0 build
framework archive, including its COPYING/license material. The owned NaN2008
configuration patch is stored separately. These browser/dependency materials
are not embedded in the firmware artifacts. Dependency license/source coverage
must follow each pinned package recipe before any future distribution.

The current-renderer prototype separately retains libjpeg-turbo 3.2.0 source
and its IJG, BSD-3-Clause and Zlib license notices. Its build is confined to a
private prefix and is not a replacement for the stock JPEG library.

Current WPE allocator portability experiments and the active width-guard patch
are retained separately under `build/wpe-mips-*.patch`. The active patch reuses
upstream unsupported-operation stubs while libpas remains disabled on MIPS32.
The original BSD-licensed headers and checksum-verified release archive are
retained; no patched allocator is included in firmware artifacts.
The separate `wpe-repatch-direct-include.patch` adds a missing direct dependency
to BSD-licensed call-linking source. It changes no feature guards or runtime code.
Browser implementation is now stopped; neither patch is deployed.

The separate MIT-licensed `prototypes/phone-auth` crate pins base64, rand, sha2,
url and zeroize. Their registry checksums and dependency graph are retained in
that prototype's Cargo.lock. It has synthetic HTTPS transport but no firmware
or physical-device integration.

The isolated `prototypes/native-spotify` continuation retains the same MIT
licensing and pinned dependency graph. Its native QR UI changes are GPL-3.0-or-later
under `build/diskos-signin-ui` and `build/diskos-spotify-signin-ui.patch`, using the
same vendored LVGL. Independent framebuffer decoding uses test-only Pillow
11.3.0 and zxing-cpp 3.0.0 wheels. Their upstream license bundles are retained in
`build/qr-decoder-linux/*dist-info/licenses/LICENSE` and inside the wheels.
These decoder packages are not linked into the native UI or firmware payloads.

The isolated `stages/account-binding` receiver/catalog sources retain the MIT
licenses and pinned librespot dependency sources. Their two Cargo.lock files
record the complete graphs. The receiver's bounded profile reader uses the
already pinned bytes, hyper and http-body-util dependencies; it adds no browser
engine or new dependency versions. UI/decoder artifacts are reused from the
verified GPL/native QR stage above. No account-binding binary is installed in
the held firmware images.

The wrapper in `src/` and build scripts are MIT licensed. `librespot/` retains
the fork's complete source and MIT license at commit
`23fc42cff37848e51f0d8eaefad1a93941b71e59`. Spotifast is MIT licensed;
its desktop source was inspected but has not been copied into this wrapper.

The analysis-only login syntax harness links the pinned NetSurf Duktape sources
and GPL-2.0 headers retained under `evidence/standalone-auth`; their original
notices and corresponding sources are preserved. Duktape retains its MIT notice.
The resulting parser is under `build/auth-parser-analysis`, outside all runtime
and firmware payloads. Captured public Spotify scripts are local compatibility
fixtures, not application code or a redistributable replacement login frontend.

The C helper uses TinyALSA at commit
`961babfe962e71d952ae734074cc89576b28a9e7`, under its BSD three-clause license.
Its source and complete notice are retained in `tinyalsa/`; the development image
also includes `TinyALSA-NOTICE.txt`. The field-wise time32-to-time64 conversion patch
is in `build/tinyalsa-time32.patch`.

The ALSA UAPI header is from Linux v4.4.94, with its original copyright and license
notice retained in `c/compat/sound/asound-upstream.h`. Its origin is
https://github.com/gregkh/linux/blob/v4.4.94/include/uapi/sound/asound.h
and its SHA-256 is pinned in `build/prepare-tinyalsa.py`. That recipe changes only
the kernel timestamp types and kernel annotations in a generated compatibility
header; it does not change the musl clock or time types. Preserve this original
header and recipe with the helper's corresponding source.

The diskOS UI is GPL-3.0-or-later. Its corresponding source, vendored LVGL
and notices are in `../diskos/ui` and `build/diskos-ui`.
The owned Spotify UI delta is retained in `build/diskos-spotify-ui.patch`,
including its corresponding new C sources under GPL-3.0-or-later. The installer and
other components retain their upstream licenses in `../diskos/NOTICE.md`
and `../diskos/licenses`. Retain those sources/notices with any distributed
UI build. The FiiO root filesystem is downloaded for this user's local build;
the generated firmware images are local artifacts and are not a redistributable
open-source firmware release.

Rust is MIT/Apache-2.0; musl is MIT; GCC runtime libraries carry the GCC Runtime
Library Exception. OpenSSL 3 uses Apache-2.0. Symphonia uses MPL-2.0. All other
Cargo dependencies retain their individual licenses. `Cargo.lock` identifies
the exact resolved versions. Before distributing a binary, generate the complete
dependency license bundle and preserve source obligations; this directory is
an experimental local development kit, not a packaged public release.

Static kernel analysis uses `marin-m/vmlinux-to-elf` at
`19683fb95b29cd31362d49e6f48ab8368f96cbdf`, under GPL-3.0-or-later. Its complete
pristine source and license are retained in `build/vmlinux-to-elf`. The owned
recovery wrapper skips a generic release-date database metadata hook; it does not
patch the upstream tree. The analysis-only venv uses Peewee 3.18.3 (MIT).
Neither dependency nor the synthetic analysis ELF is embedded in the firmware.

The isolated `prototypes/phone-auth/Cargo.lock` pins the phone authorization
simulation dependencies, including reqwest 0.12.28 (MIT/Apache-2.0), native-tls
0.2.18 (MIT/Apache-2.0), openssl 0.10.81 (Apache-2.0) and openssl-src
300.6.1+3.6.3 (MIT/Apache-2.0 wrapper; OpenSSL 3.6.3 Apache-2.0 source).
Its MIPS binary statically includes musl and the real GCC unwind runtime; the
existing runtime license requirements above apply. None of this prototype is
embedded in the firmware images. Rust 1.96.1 source is privately patched only
to select the SDK's GCC unwind implementation; `build/use-gcc-unwind.py` records
that change. Google Chrome is the externally installed browser used for the
synthetic phone test. Playwright is installed outside the project solely for
verification and is not a firmware dependency.

## Firmware recipe and portable installer (2026-10-16)

`firmware/image/upstream/` vendors diskOS installer 1.2.1 from
`b0hemia/diskos` commit `4cd4a60003944b0cf4e8e5fb9feac2d07ea87df9`.
Its Python installer is MIT; the unchanged source, LICENSE, NOTICE.md and license
texts are retained. `UPSTREAM.json` identifies every vendored input. The original
mq_ui/artdec/OTA key are omitted in favor of this repository's matching builds
with OTA disabled. The DISC extension is `firmware/image/recipe.py`.

Release packaging verifies pinned diskOS host-tool archives and carries their
complete corresponding source, recipes, licenses and SPL source alongside the
native tools. See upstream NOTICE.md for GPL/LGPL source and relink obligations,
including static Linux libraries, private macOS dylibs and Windows MSYS runtime.
`installer/requirements.txt` pins PyUSB and PyCryptodome versions and distribution
hashes. Our UI/helper GPL source travels in the source tarball with each release.
FiiO firmware is supplied/downloaded by each user and is never redistributed.
