/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_RTSP_PARSER_H
#define DISC_RTSP_PARSER_H
#include <stddef.h>
#include <stdint.h>

/* Fixed limits; deliberately not caller-tunable. */
#define DISC_RTSP_HEADER_MAX 8192u /* status line through blank-line CRLF */
#define DISC_RTSP_BODY_MAX 4096u   /* largest admitted Content-Length */
#define DISC_RTSP_FIELDS_MAX 32u   /* header field lines, known or unknown */

enum disc_rtsp_result {
    DISC_RTSP_INVALID_ARGUMENT = 0, /* nothing read, *out not written */
    DISC_RTSP_NEED_MORE = 1,        /* incomplete, no error yet; *out zeroed */
    DISC_RTSP_MALFORMED = 2,        /* error; no extension valid; *out zeroed */
    DISC_RTSP_COMPLETE = 3          /* first response framed; *out filled */
};

struct disc_rtsp_response {
    uint32_t status_code;     /* 100..599 as received; success is not implied */
    uint32_t cseq;            /* always equals the caller's expected CSeq */
    uint32_t field_count;     /* header field lines, <= DISC_RTSP_FIELDS_MAX */
    uint8_t content_length_present;
    uint8_t transport_present;
    size_t header_bytes;      /* body begins at this offset in buf */
    size_t body_length;       /* Content-Length, 0 when absent */
    size_t consumed;          /* header_bytes + body_length; later bytes untouched */
    size_t transport_offset;  /* OWS-trimmed Transport value; opaque, unparsed */
    size_t transport_length;
};

/* Frames exactly one RTSP/1.0 response at the start of buf[0, len).
 *
 * Preconditions (C, not checked): buf names len readable bytes, out names one
 * writable struct, and neither is modified concurrently. uintptr_t conversion
 * must preserve flat address order on the admitted target.
 *
 * NULL buf/out, len whose end overflows the address space, or any byte overlap
 * between buf[0, len) and *out returns DISC_RTSP_INVALID_ARGUMENT before any
 * read of buf and without writing *out. An empty range (len 0) overlaps no
 * byte, so a non-NULL buf with len 0 is admitted wherever it points and gives
 * NEED_MORE with *out zeroed and buf unread.
 *
 * NEED_MORE means only that no error has been detected yet; it does not
 * promise that some extension is valid. Byte-class, token, status-line and
 * CRLF checks run on partial lines. CSeq and Content-Length syntax and
 * limits, the expected CSeq, duplicates, Transfer-Encoding, a missing colon
 * and the field count wait for the line's CRLF; a missing CSeq waits for the
 * blank line; remaining header capacity is not forecast while len < 8192.
 * MALFORMED is returned only for a detected error that no extension repairs.
 *
 * Once arguments are admitted, the parser reads at most
 * buf[0, min(len, DISC_RTSP_HEADER_MAX)) and stops at the blank line, so on
 * COMPLETE it has read only buf[0, header_bytes): never the body or
 * pipelined bytes. It never writes buf, allocates nothing and calls nothing
 * beyond memset/memcpy into *out. */
enum disc_rtsp_result disc_rtsp_parse_response(const uint8_t *buf, size_t len,
                                               uint32_t expected_cseq,
                                               struct disc_rtsp_response *out);
#endif
