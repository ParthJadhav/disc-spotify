# Binary size and userdata budget (#32)

Rust sources: `origin/main` at `60a5b3c`, 17 October 2026; no device access.
The pinned SDK/image and locked dependencies are unchanged. Both binaries remain
static MIPS32r2 o32 soft-float NaN2008. Existing main-checkout UI/art builds were
reused identically in both sets, without rebuilding or editing UI.

Bytes before → after: native **12,012,520 → 10,138,884**; helper
**4,486,924 → 3,375,532**; signed bundle **20,741,114 → 17,756,085**.
Two sets + updater safety reserve + metadata: **70,113,888**, leaving **816,544** bytes before other userdata.

The measurements, hashes, test results and capacity arithmetic are in
[measurements.json](measurements.json). Symbol attribution uses the unstripped
analysis variants, recorded separately from normal stripped deployment builds.
The SDK's `nm -S --size-sort --radix=d --demangle` produced the largest 20
file-backed symbols for [native](native-top-20.txt) and [helper](helper-top-20.txt).
The corresponding [native](native-top-20-memory.txt) and
[helper](helper-top-20-memory.txt) memory lists include BSS. Native's large FFT
BSS tables occupy no bundle bytes. Symbol sizes are not whole-crate totals.

[Fat LTO](https://doc.rust-lang.org/cargo/reference/profiles.html#lto) and size optimization retain native abort and helper unwind. DACP request/
worker guards and bridge cleanup require `catch_unwind`; release panic diagnostics
are tested. `panic_immediate_abort` is excluded because it bypasses panic hooks
and helper recovery. CPU/relocation settings already match the target; no changes.
Tokio multithread runtime, Hyper HTTP/2, serde derives and supported audio codecs
remain used. OpenSSL already disables engines on musl and several unused ciphers;
`openssl-sys` unconditionally enables its legacy build feature. TLS, provider and
RAOP crypto behavior are retained rather than introducing a new crypto backend.

Stripping removes non-loaded symbols; its savings do not imply RSS savings. LTO/
C optimization reduce nominal ELF load sizes. Runtime RSS, stack, throughput and
hardware playback remain unmeasured. No UPX or self-unpacking executable is used.

Stock BusyBox's saved inventory advertises gzip and xz decompressors. Compressed
copies are transport experiments: the updater still accepts only raw DSPU bytes.
Streaming decompression to SD would avoid a resident unpacked executable buffer;
gzip or xz preset 0 avoids preset 6's 8 MiB dictionary. Stock decoder execution
and its RSS were not tested.

Retain the 32 MiB updater safety reserve (pending #32; native scratch is RAM tmpfs) and the current 1 MiB metadata margin. Raw two-set arithmetic
excludes other userdata and the standing UI copy. Current install-before-GC also
needs a temporary third set. Recommend a separate retention-policy change: verify
an SD bundle fully, durably select the read-only `/opt` baseline, then retire the
userdata release before extraction. Keep one installed release plus baseline
rollback, and retain actual `statvfs` admission; do not lower the reserve.
