# Artifact float selection (#57)

Image and OTA packaging previously selected their native/helper ELF gate from
the current shell's `DISC_FLOAT` (default hard). A valid soft-float release could
therefore fail when assembled elsewhere. Portable installer staging also dropped
the build's `FLOAT` sidecars.

The shared gate now reads a regular, non-symlink sibling label, accepts only
`soft` or `hard`, and validates the ELF against it. Native and helper are checked
independently. Staging writes canonical labels using the validated component
manifest, which already records their modes and binary hashes.

Old unlabelled hard-float installers remain supported through the existing hard
ABI gate. Unlabelled soft binaries fail; malformed labels do not fall back.
`DISC_FLOAT` still selects compiler configuration, but is not a packaging input.

The installer tampering regression now mutates a valid ELF payload and requires
the pinned-manifest mismatch error, with a separate missing-binary assertion.
Previously it only proved that a truncated ELF was invalid.

## Evidence and remaining scope

The mixed soft-helper/hard-native regression failed against the old recipe
(`unexpected fp_abi=3`). The repaired fixture retains correct O32/FP64-or-soft
ABI geometry. Host tests cover malformed labels, mismatched labels, missing
labels, installer staging and an update accepted by the existing updater parser.
The existing real native/helper MIPS artifacts also pass the new gate when
`DISC_FLOAT=soft` is set in the packaging process.

Validation completed with 40 installer tests and 70 firmware tests passing:
`python3 -m unittest discover -s installer/tests -v` and
`python3 -m unittest discover -s firmware/tests -v`. The latter exercises the
actual updater C code compiled for the host, including acceptance of the mixed
artifact bundle. Independent correctness review found no remaining issues.

Issue #57 remains open: per-binary float fields in the signed OTA manifest need
a compatible schema migration. The installed `dspu-1` parser rejects extra
fields; this patch preserves that format. The UI startup CPU observation is also
still pending device profiling. This work does not change device runtime code,
flash a device, or rebuild the previously delivered personal-preview image.
