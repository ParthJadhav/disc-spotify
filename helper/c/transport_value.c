/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "transport_value.h"
#include <string.h>

static int ows(uint8_t c)
{
    return c == ' ' || c == '\t';
}

static int token(uint8_t c)
{
    return (c >= '0' && c <= '9') || (c >= 'A' && c <= 'Z') ||
           (c >= 'a' && c <= 'z') || c == '!' || c == '#' ||
           c == '$' || c == '%' || c == '&' || c == '\'' ||
           c == '*' || c == '+' || c == '-' || c == '.' ||
           c == '^' || c == '_' || c == '`' || c == '|' || c == '~';
}

static uint8_t lower(uint8_t c)
{
    return c >= 'A' && c <= 'Z' ? (uint8_t)(c + ('a' - 'A')) : c;
}

/* All literals have separately supplied sizes; never strlen on input. */
static int equal_ci(const uint8_t *p, size_t n, const char *s, size_t sn)
{
    size_t i;
    if (n != sn) return 0;
    for (i = 0; i < n; ++i)
        if (lower(p[i]) != (uint8_t)s[i]) return 0;
    return 1;
}

static int port(const uint8_t *p, size_t n, uint16_t *out)
{
    size_t i;
    unsigned int v = 0;
    if (n == 0) return 0;
    for (i = 0; i < n; ++i) {
        unsigned int d;
        if (p[i] < '0' || p[i] > '9') return 0;
        d = (unsigned int)(p[i] - '0');
        if (v > (65535u - d) / 10u) return 0;
        v = v * 10u + d;
    }
    if (v == 0) return 0;
    *out = (uint16_t)v;
    return 1;
}

enum disc_transport_result disc_transport_parse_value(
    const uint8_t *value, size_t length, struct disc_transport_value *out)
{
    uintptr_t start, end, os, oe;
    size_t i = 0, j, count = 0;
    unsigned int seen = 0;
    struct disc_transport_value parsed;

    if (value == NULL || out == NULL) return DISC_TRANSPORT_INVALID_ARGUMENT;
    start = (uintptr_t)value;
    os = (uintptr_t)out;
    if ((uintmax_t)length > (uintmax_t)(UINTPTR_MAX - start) ||
        (uintmax_t)sizeof(*out) > (uintmax_t)(UINTPTR_MAX - os))
        return DISC_TRANSPORT_INVALID_ARGUMENT;
    end = start + (uintptr_t)length;
    oe = os + (uintptr_t)sizeof(*out);
    if (length != 0 && start < oe && os < end)
        return DISC_TRANSPORT_INVALID_ARGUMENT;
    if (length > DISC_TRANSPORT_VALUE_MAX)
        return DISC_TRANSPORT_INVALID_ARGUMENT;

    memset(out, 0, sizeof(*out));
    if (length == 0)
        return DISC_TRANSPORT_MALFORMED;
    memset(&parsed, 0, sizeof(parsed));
    /* HTAB is the sole control admitted, and only at grammar OWS positions.
     * Reject obs-text even though the outer response framer admits it. */
    for (j = 0; j < length; ++j)
        if ((value[j] < 0x20 && value[j] != '\t') || value[j] >= 0x7f)
            return DISC_TRANSPORT_MALFORMED;
    while (i < length && ows(value[i])) ++i;
    if (length - i < 11u || memcmp(value + i, "RTP/AVP/UDP", 11u) != 0)
        return DISC_TRANSPORT_MALFORMED;
    i += 11u;
    while (i < length && ows(value[i])) ++i;
    while (i < length) {
        size_t ns, nn, vs = 0, vn = 0;
        int has_value = 0, quoted = 0;
        unsigned int bit = 0;
        if (value[i++] != ';' || ++count > DISC_TRANSPORT_PARAMS_MAX)
            return DISC_TRANSPORT_MALFORMED;
        while (i < length && ows(value[i])) ++i;
        ns = i;
        while (i < length && token(value[i])) ++i;
        nn = i - ns;
        if (nn == 0) return DISC_TRANSPORT_MALFORMED;
        while (i < length && ows(value[i])) ++i;
        if (i < length && value[i] == '=') {
            has_value = 1;
            ++i;
            while (i < length && ows(value[i])) ++i;
            if (i < length && value[i] == '"') {
                quoted = 1;
                vs = ++i;
                while (i < length && value[i] != '"') {
                    /* No quoted-pair dialect: reject every backslash.
                     * SP/punctuation (including ; and ,) are data here. */
                    if (value[i] < 0x20 || value[i] == '\\')
                        return DISC_TRANSPORT_MALFORMED;
                    ++i;
                }
                if (i == length) return DISC_TRANSPORT_MALFORMED;
                vn = i - vs;
                ++i;
            } else {
                vs = i;
                while (i < length && token(value[i])) ++i;
                vn = i - vs;
                if (vn == 0) return DISC_TRANSPORT_MALFORMED;
            }
            while (i < length && ows(value[i])) ++i;
        }
        /* Complete field consumption: commas, junk and unquoted spaces
         * cannot hide a second offer or a partial numeric value. */
        if (i < length && value[i] != ';') return DISC_TRANSPORT_MALFORMED;

        if (equal_ci(value + ns, nn, "multicast", 9u) ||
            equal_ci(value + ns, nn, "source", 6u) ||
            equal_ci(value + ns, nn, "destination", 11u))
            return DISC_TRANSPORT_MALFORMED;
        if (equal_ci(value + ns, nn, "unicast", 7u)) bit = 1u;
        else if (equal_ci(value + ns, nn, "server_port", 11u)) bit = 2u;
        else if (equal_ci(value + ns, nn, "control_port", 12u)) bit = 4u;
        else if (equal_ci(value + ns, nn, "timing_port", 11u)) bit = 8u;
        else if (equal_ci(value + ns, nn, "mode", 4u)) bit = 16u;
        else if (equal_ci(value + ns, nn, "interleaved", 11u)) bit = 32u;
        if (bit != 0) {
            if ((seen & bit) != 0) return DISC_TRANSPORT_MALFORMED;
            seen |= bit;
            if (bit == 1u) {
                if (has_value) return DISC_TRANSPORT_MALFORMED;
            } else if (bit == 16u) {
                if (!has_value || !equal_ci(value + vs, vn, "record", 6u))
                    return DISC_TRANSPORT_MALFORMED;
                parsed.mode_present = 1;
                parsed.mode = DISC_TRANSPORT_MODE_RECORD;
            } else if (bit == 32u) {
                /* UDP compatibility echo only; no channel/TCP/media output. */
                if (!has_value || quoted || vn != 3u ||
                    memcmp(value + vs, "0-1", 3u) != 0)
                    return DISC_TRANSPORT_MALFORMED;
            } else {
                uint16_t v;
                if (!has_value || quoted || !port(value + vs, vn, &v))
                    return DISC_TRANSPORT_MALFORMED;
                if (bit == 2u) parsed.server_port = v;
                else if (bit == 4u) parsed.control_port = v;
                else parsed.timing_port = v;
            }
        }
    }
    if ((seen & 15u) != 15u) return DISC_TRANSPORT_MALFORMED;
    memcpy(out, &parsed, sizeof(*out));
    return DISC_TRANSPORT_COMPLETE;
}
