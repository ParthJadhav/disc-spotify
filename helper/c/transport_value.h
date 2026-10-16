/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_TRANSPORT_VALUE_H
#define DISC_TRANSPORT_VALUE_H
#include <stddef.h>
#include <stdint.h>

#define DISC_TRANSPORT_VALUE_MAX 512u
#define DISC_TRANSPORT_PARAMS_MAX 16u

enum disc_transport_result {
    DISC_TRANSPORT_INVALID_ARGUMENT = 0,
    DISC_TRANSPORT_MALFORMED = 1,
    DISC_TRANSPORT_COMPLETE = 2
};

enum disc_transport_mode {
    DISC_TRANSPORT_MODE_UNSPECIFIED = 0,
    DISC_TRANSPORT_MODE_RECORD = 1
};

struct disc_transport_value {
    uint16_t server_port;
    uint16_t control_port;
    uint16_t timing_port;
    uint8_t mode_present;
    enum disc_transport_mode mode;
};

/* Parse one COMPLETE value, not a stream prefix or a whole header/response.
 * Requires exact RTP/AVP/UDP, bare unicast, and each of the three ports once.
 * Optional mode is record (bare/quoted; ASCII case-insensitive). No strings,
 * addresses, credentials, inferred direction or default ports are returned.
 * One optional interleaved=0-1 is admitted ONLY as an exact bare UDP echo;
 * its name is ASCII case-insensitive. It is discarded, never a channel
 * selection, TCP route or return-media path. Other values/duplicates fail.
 * Caller ALWAYS supplies destination 127.0.0.1 independently of this result.
 *
 * Preconditions: out is one writable struct; each input byte actually read
 * is accessible; input is immutable and neither object changes concurrently.
 * Pointer-to-uintptr_t conversion preserves flat numeric address ordering.
 * Length <=512 requires len readable bytes. Length >512 is INVALID_ARGUMENT,
 * rejected unread with no writes.
 * No pointer arithmetic is performed outside those accessible objects.
 *
 * NULL input/out, length >512, input/output end-address overflow, or overlap
 * returns INVALID_ARGUMENT without input reads or ANY output writes. Empty
 * non-NULL input may alias out (no input read); it returns MALFORMED and
 * zeroes out. NULL remains invalid even at length zero.
 * Admitted arguments always zero all bytes of out; only COMPLETE fills it.
 * The length cap is checked before any input read or output write. No allocation,
 * syscalls, mutable globals, locale, NUL termination or upstream execution.
 * Grammar/dialect and limits are fully documented in README.md. */
enum disc_transport_result disc_transport_parse_value(
    const uint8_t *value, size_t length, struct disc_transport_value *out);
#endif
