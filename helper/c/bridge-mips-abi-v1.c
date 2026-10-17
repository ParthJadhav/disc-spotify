/* SPDX-License-Identifier: GPL-3.0-or-later */
/* SOURCE_HOLD: independent Linux MIPS32r2/o32 NaN2008 layout witness.
 * Soft-float by default; DISC_HARD_FLOAT_FP64 explicitly requires hard FP64.
 * Compile only; no main, constructors, calls or runtime checks. All six held
 * headers are covered. bridge-v1.rs uses repr(C), usize, c_uint, c_int and
 * Option<unsafe extern "C" fn(...)>; this checks their expected C side only.
 * ROOT must independently bind the Rust target layout/link closure. The old
 * Linux/AArch64 witness is preserved and is not included or bypassed. */
#if !defined(__STDC_VERSION__) || __STDC_VERSION__ < 201112L
#error "C11 static assertions and generic selections are required."
#endif
#if !defined(__linux__) || !defined(__mips__) || !defined(__mips) || __mips != 32
#error "This witness requires Linux MIPS32."
#endif
#if !defined(__mips_isa_rev) || __mips_isa_rev != 2
#error "This witness requires MIPS32 revision 2."
#endif
#if !defined(_MIPS_SIM) || !defined(_ABIO32) || _MIPS_SIM != _ABIO32 || _ABIO32 != 1
#error "This witness requires the o32 ABI."
#endif
#if defined(DISC_HARD_FLOAT_FP64)
#if !defined(__mips_hard_float) || defined(__mips_soft_float) || !defined(__mips_fpr) || __mips_fpr != 64
#error "Hard-float qualification requires 64-bit FPU registers."
#endif
#else
#if !defined(__mips_soft_float) || defined(__mips_hard_float)
#error "This witness requires soft-float, not the stock hard-FP64 ABI."
#endif
#endif
#if !defined(__mips_nan2008) || __mips_nan2008 != 1
#error "This witness requires NaN2008."
#endif
#if !defined(__BYTE_ORDER__) || !defined(__ORDER_LITTLE_ENDIAN__) || __BYTE_ORDER__ != __ORDER_LITTLE_ENDIAN__
#error "This witness requires little-endian byte order."
#endif
#if defined(__mips16) || defined(__mips_micromips)
#error "MIPS16 and microMIPS are outside this target profile."
#endif
#include <limits.h>
#include <stddef.h>
#include <stdint.h>
#include "pcm_packetizer.h"
#include "alac_tail.h"
#include "alac352.h"
#include "rtp_audio.h"
#include "rtsp_parser.h"
#include "transport_value.h"
#define A(expr) _Static_assert((expr), #expr)
#define L(type, size, align) A(sizeof(type) == (size)); A(_Alignof(type) == (align))
#define T(expr, type) A(_Generic((expr), type: 1, default: 0))
#define M(st, member, offset, type, bytes) \
    A(offsetof(st, member) == (offset)); \
    A(sizeof(((st *)0)->member) == (bytes)); \
    T(&((st *)0)->member, type *)
A(CHAR_BIT == 8);
A(INT_MIN == (-2147483647 - 1)); A(INT_MAX == 2147483647);
A(UINT_MAX == 4294967295U);
A(UINT8_MAX == 255); A(UINT16_MAX == 65535); A(UINT32_MAX == 4294967295U);
A(UINT64_MAX == UINT64_C(18446744073709551615));
A(SIZE_MAX == UINT32_MAX); A(UINTPTR_MAX == UINT32_MAX);
A(LONG_MIN == (-2147483647L - 1L)); A(LONG_MAX == 2147483647L);
A(ULONG_MAX == 4294967295UL);
L(long, 4, 4); L(unsigned long, 4, 4);
T((size_t)0, unsigned int); T((uintptr_t)0, unsigned int);
T((uint32_t)0, unsigned int);
L(int, 4, 4);
L(unsigned int, 4, 4);
L(uint8_t, 1, 1);
L(uint16_t, 2, 2);
L(uint32_t, 4, 4);
L(uint64_t, 8, 8);
L(size_t, 4, 4);
L(uintptr_t, 4, 4);
L(void *, 4, 4);
L(const uint8_t *, 4, 4);
L(struct disc_pcm_packetizer *, 4, 4);
L(struct disc_rtsp_response *, 4, 4);
L(struct disc_transport_value *, 4, 4);
L(disc_pcm_emit, 4, 4);
L(enum disc_pcm_state, 4, 4); T((enum disc_pcm_state)0, unsigned int);
L(enum disc_pcm_result, 4, 4); T((enum disc_pcm_result)0, unsigned int);
L(enum disc_rtsp_result, 4, 4); T((enum disc_rtsp_result)0, unsigned int);
L(enum disc_transport_result, 4, 4); T((enum disc_transport_result)0, unsigned int);
L(enum disc_transport_mode, 4, 4); T((enum disc_transport_mode)0, unsigned int);
L(struct disc_pcm_packetizer, 1412, 4);
A(offsetof(struct disc_pcm_packetizer, carry) == 0);
A(sizeof(((struct disc_pcm_packetizer *)0)->carry) == 1404);
T(&((struct disc_pcm_packetizer *)0)->carry, uint8_t (*)[1404]);
M(struct disc_pcm_packetizer, frames, 1404, size_t, 4);
M(struct disc_pcm_packetizer, state, 1408, enum disc_pcm_state, 4);
L(struct disc_rtsp_response, 36, 4);
M(struct disc_rtsp_response, status_code, 0, uint32_t, 4);
M(struct disc_rtsp_response, cseq, 4, uint32_t, 4);
M(struct disc_rtsp_response, field_count, 8, uint32_t, 4);
M(struct disc_rtsp_response, content_length_present, 12, uint8_t, 1);
M(struct disc_rtsp_response, transport_present, 13, uint8_t, 1);
M(struct disc_rtsp_response, header_bytes, 16, size_t, 4);
M(struct disc_rtsp_response, body_length, 20, size_t, 4);
M(struct disc_rtsp_response, consumed, 24, size_t, 4);
M(struct disc_rtsp_response, transport_offset, 28, size_t, 4);
M(struct disc_rtsp_response, transport_length, 32, size_t, 4);
L(struct disc_transport_value, 12, 4);
M(struct disc_transport_value, server_port, 0, uint16_t, 2);
M(struct disc_transport_value, control_port, 2, uint16_t, 2);
M(struct disc_transport_value, timing_port, 4, uint16_t, 2);
M(struct disc_transport_value, mode_present, 6, uint8_t, 1);
M(struct disc_transport_value, mode, 8, enum disc_transport_mode, 4);
A(DISC_PCM_IDLE == 0);
A(DISC_PCM_ACTIVE == 1);
A(DISC_PCM_BUSY == 2);
A(DISC_PCM_STOPPED == 3);
A(DISC_PCM_FAILED == 4);
A(DISC_PCM_INVALID == 0);
A(DISC_PCM_OK == 1);
A(DISC_PCM_SEND_FAILED == 2);
A(DISC_RTSP_INVALID_ARGUMENT == 0);
A(DISC_RTSP_NEED_MORE == 1);
A(DISC_RTSP_MALFORMED == 2);
A(DISC_RTSP_COMPLETE == 3);
A(DISC_TRANSPORT_INVALID_ARGUMENT == 0);
A(DISC_TRANSPORT_MALFORMED == 1);
A(DISC_TRANSPORT_COMPLETE == 2);
A(DISC_TRANSPORT_MODE_UNSPECIFIED == 0);
A(DISC_TRANSPORT_MODE_RECORD == 1);
A(DISC_PCM_CARRY_BYTES == 1404);
A(DISC_PCM_INPUT_MAX == 4096);
A(DISC_ALAC_TAIL_MAX_FRAMES == 352);
A(DISC_ALAC_TAIL_MAX_PARTIAL_FRAMES == 351);
A(DISC_ALAC_TAIL_BYTES_PER_FRAME == 4);
A(DISC_ALAC_TAIL_PARTIAL_OVERHEAD == 8);
A(DISC_ALAC_TAIL_MAX_PACKET_BYTES == 1412);
A(DISC_ALAC352_FRAMES == 352);
A(DISC_ALAC352_PCM_BYTES == 1408);
A(DISC_ALAC352_PACKET_BYTES == 1412);
A(DISC_RTP_HEADER_BYTES == 12);
A(DISC_RTP_PAYLOAD_MAX == 1412);
A(DISC_RTP_PACKET_MAX == 1424);
A(DISC_RTSP_HEADER_MAX == 8192);
A(DISC_RTSP_BODY_MAX == 4096);
A(DISC_RTSP_FIELDS_MAX == 32);
A(DISC_TRANSPORT_VALUE_MAX == 512);
A(DISC_TRANSPORT_PARAMS_MAX == 16);
typedef int (*expected_emit)(void *, const uint8_t *, size_t, size_t);
T((disc_pcm_emit)0, expected_emit);
typedef enum disc_pcm_result (*begin_fn)(struct disc_pcm_packetizer *);
typedef enum disc_pcm_result (*feed_fn)(struct disc_pcm_packetizer *, const uint8_t *, size_t, disc_pcm_emit, void *);
typedef enum disc_pcm_result (*finish_fn)(struct disc_pcm_packetizer *, disc_pcm_emit, void *);
typedef size_t (*tail_fn)(const uint8_t *, size_t, size_t, uint8_t *, size_t);
typedef size_t (*full_fn)(const uint8_t *, size_t, uint8_t *, size_t);
typedef size_t (*rtp_fn)(const uint8_t *, size_t, size_t, uint16_t, uint32_t, uint32_t, int, uint8_t *, size_t);
typedef enum disc_rtsp_result (*rtsp_fn)(const uint8_t *, size_t, uint32_t, struct disc_rtsp_response *);
typedef enum disc_transport_result (*transport_fn)(const uint8_t *, size_t, struct disc_transport_value *);
T(&disc_pcm_begin, begin_fn);
T(&disc_pcm_feed, feed_fn);
T(&disc_pcm_discard, begin_fn);
T(&disc_pcm_finish, finish_fn);
T(&disc_alac_tail_pack, tail_fn);
T(&disc_alac352_pack, full_fn);
T(&disc_rtp_audio_pack, rtp_fn);
T(&disc_rtsp_parse_response, rtsp_fn);
T(&disc_transport_parse_value, transport_fn);
#undef M
#undef T
#undef L
#undef A
