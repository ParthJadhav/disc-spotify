/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <string.h>
#include "rtsp_parser.h"

#define NAME_IS(s, n, lower) name_is((s), (n), (lower), sizeof(lower) - 1u)

static int is_digit(uint8_t c)
{
    return c >= '0' && c <= '9';
}

/* RFC 9110 token character. */
static int is_tchar(uint8_t c)
{
    static const char extra[] = "!#$%&'*+-.^_`|~";
    size_t i;

    if (is_digit(c) || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'))
        return 1;
    for (i = 0; i + 1u < sizeof extra; i++)
        if (c == (uint8_t)extra[i])
            return 1;
    return 0;
}

/* Status reason: printable ASCII, SP or HTAB. NUL, other controls, DEL and
 * >= 0x80 fail. */
static int is_reason(uint8_t c)
{
    return c == '\t' || (c >= 0x20u && c <= 0x7eu);
}

/* Field value: reason bytes plus opaque obs-text 0x80..0xff. NUL, other
 * controls and DEL still fail; CR and LF never reach here. */
static int is_value(uint8_t c)
{
    return is_reason(c) || c >= 0x80u;
}

static int is_ows(uint8_t c)
{
    return c == ' ' || c == '\t';
}

/* ASCII case-insensitive; lower must already be lower case. */
static int name_is(const uint8_t *name, size_t n,
                   const char *lower, size_t lower_n)
{
    size_t i;

    if (n != lower_n)
        return 0;
    for (i = 0; i < n; i++) {
        uint8_t c = name[i];
        if (c >= 'A' && c <= 'Z')
            c = (uint8_t)(c + 32u);
        if (c != (uint8_t)lower[i])
            return 0;
    }
    return 1;
}

/* Nonempty digits only: no sign, space or prefix. Leading zeros are
 * admitted; the per-digit check keeps v <= limit, and the header cap bounds
 * the digit count. */
static int parse_decimal(const uint8_t *s, size_t n, uint32_t limit,
                         uint32_t *value)
{
    uint32_t v = 0;
    size_t i;

    if (n == 0)
        return 0;
    for (i = 0; i < n; i++) {
        uint32_t d;
        if (!is_digit(s[i]))
            return 0;
        d = (uint32_t)(s[i] - '0');
        if (d > limit || v > (limit - d) / 10u)
            return 0;
        v = v * 10u + d;
    }
    *value = v;
    return 1;
}

/* "RTSP/1.0" SP 3DIGIT (100..599) SP reason. Checks the n bytes present;
 * a complete line must also reach the reason phrase. */
static int status_line_ok(const uint8_t *s, size_t n, int complete,
                          uint32_t *code)
{
    static const char version[] = "RTSP/1.0 ";
    size_t i;

    for (i = 0; i < n; i++) {
        uint8_t c = s[i];
        if (i < 9u) {
            if (c != (uint8_t)version[i])
                return 0;
        } else if (i == 9u) {
            if (c < '1' || c > '5')
                return 0;
        } else if (i < 12u) {
            if (!is_digit(c))
                return 0;
        } else if (i == 12u) {
            if (c != ' ')
                return 0;
        } else if (!is_reason(c)) {
            return 0;
        }
    }
    if (!complete)
        return 1;
    if (n < 13u)
        return 0;
    *code = (uint32_t)(s[9] - '0') * 100u + (uint32_t)(s[10] - '0') * 10u +
            (uint32_t)(s[11] - '0');
    return 1;
}

/* token ":" value bytes, n > 0. Lexical only: typed checks wait for CRLF.
 * Rejects leading SP/HTAB (folding), empty names and whitespace before the
 * colon. *colon stays n until a colon is present. */
static int field_line_ok(const uint8_t *s, size_t n, size_t *colon)
{
    size_t i = 0;

    while (i < n && is_tchar(s[i]))
        i++;
    *colon = n;
    if (i == n)
        return 1;
    if (i == 0 || s[i] != ':')
        return 0;
    *colon = i;
    for (i++; i < n; i++)
        if (!is_value(s[i]))
            return 0;
    return 1;
}

static int args_ok(const uint8_t *buf, size_t len,
                   const struct disc_rtsp_response *out)
{
    uintptr_t b, o;

    if (buf == NULL || out == NULL)
        return 0;
    b = (uintptr_t)(const void *)buf;
    o = (uintptr_t)(const void *)out;
    if ((uintmax_t)len > (uintmax_t)(UINTPTR_MAX - b) ||
        o > UINTPTR_MAX - sizeof *out)
        return 0;
    /* An empty input range overlaps no byte, wherever buf points. */
    if (len > 0u && b < o + sizeof *out && o < b + len)
        return 0;
    return 1;
}

static enum disc_rtsp_result reject(struct disc_rtsp_response *out,
                                    enum disc_rtsp_result result)
{
    memset(out, 0, sizeof *out);
    return result;
}

enum disc_rtsp_result disc_rtsp_parse_response(const uint8_t *buf, size_t len,
                                               uint32_t expected_cseq,
                                               struct disc_rtsp_response *out)
{
    struct disc_rtsp_response r;
    size_t window, pos = 0;
    int seen_status = 0, seen_cseq = 0;

    if (!args_ok(buf, len, out))
        return DISC_RTSP_INVALID_ARGUMENT;
    memset(&r, 0, sizeof r);
    window = len < DISC_RTSP_HEADER_MAX ? len : DISC_RTSP_HEADER_MAX;

    for (;;) {
        const uint8_t *line = buf + pos;
        size_t start = pos, n, colon = 0, vs, ve;
        int complete = 0;

        /* Exact CRLF: bare LF or CR+other is malformed; a CR in the last
         * window byte is undecided. */
        while (pos < window) {
            if (buf[pos] == '\n')
                return reject(out, DISC_RTSP_MALFORMED);
            if (buf[pos] == '\r') {
                if (window - pos >= 2u) {
                    if (buf[pos + 1u] != '\n')
                        return reject(out, DISC_RTSP_MALFORMED);
                    complete = 1;
                }
                break;
            }
            pos++;
        }
        n = pos - start;
        if (!seen_status) {
            if (!status_line_ok(line, n, complete, &r.status_code))
                return reject(out, DISC_RTSP_MALFORMED);
        } else if (n > 0 && !field_line_ok(line, n, &colon)) {
            return reject(out, DISC_RTSP_MALFORMED);
        }
        if (!complete)
            return reject(out, len >= DISC_RTSP_HEADER_MAX ?
                                   DISC_RTSP_MALFORMED : DISC_RTSP_NEED_MORE);
        pos += 2u;
        if (!seen_status) {
            seen_status = 1;
            continue;
        }
        if (n == 0)
            break;
        if (colon == n || ++r.field_count > DISC_RTSP_FIELDS_MAX)
            return reject(out, DISC_RTSP_MALFORMED);

        vs = colon + 1u;
        ve = n;
        while (vs < ve && is_ows(line[vs]))
            vs++;
        while (ve > vs && is_ows(line[ve - 1u]))
            ve--;
        if (NAME_IS(line, colon, "cseq")) {
            uint32_t v;
            if (seen_cseq ||
                !parse_decimal(line + vs, ve - vs, UINT32_MAX, &v) ||
                v != expected_cseq)
                return reject(out, DISC_RTSP_MALFORMED);
            seen_cseq = 1;
            r.cseq = v;
        } else if (NAME_IS(line, colon, "content-length")) {
            uint32_t v;
            if (r.content_length_present ||
                !parse_decimal(line + vs, ve - vs, DISC_RTSP_BODY_MAX, &v))
                return reject(out, DISC_RTSP_MALFORMED);
            r.content_length_present = 1;
            r.body_length = v;
        } else if (NAME_IS(line, colon, "transport")) {
            if (r.transport_present)
                return reject(out, DISC_RTSP_MALFORMED);
            r.transport_present = 1;
            r.transport_offset = start + vs;
            r.transport_length = ve - vs;
        } else if (NAME_IS(line, colon, "transfer-encoding")) {
            return reject(out, DISC_RTSP_MALFORMED);
        }
    }

    if (!seen_cseq)
        return reject(out, DISC_RTSP_MALFORMED);
    r.header_bytes = pos;
    if (len - pos < r.body_length)
        return reject(out, DISC_RTSP_NEED_MORE);
    r.consumed = pos + r.body_length;
    memcpy(out, &r, sizeof r);
    return DISC_RTSP_COMPLETE;
}
