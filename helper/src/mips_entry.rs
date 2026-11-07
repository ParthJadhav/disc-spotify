// SPDX-License-Identifier: GPL-3.0-or-later
// SOURCE_HOLD: compile-time MIPS Rust layout/signature witness entry for the
// resident noncapture bridge. This crate root includes bridge.rs at crate
// root. Shared C ABI assertions remain unchanged; the diagnostic-only
// emit_capture assertion is omitted. Crypto/control are exact retained modules. It adds only `const _` assertions: no new main, behavior,
// dependency, build script or runtime check. Expectations mirror the completed
// C witness bridge-mips-abi-v1.c. ROOT alone compiles; nothing is qualified here.
// Custom target JSON, mips32r2, o32, selected float ABI, NaN2008, panic and codegen
// policy are not visible in this cfg and stay external obligations (README).
#[cfg(all(target_arch = "mips", not(all(target_os = "linux", target_arch = "mips", target_endian = "little",
              target_pointer_width = "32", target_env = "musl"))))]
compile_error!("bridge-mips-entry-v1 requires Linux/mips/little-endian/32-bit/musl.");

include!("./bridge.rs");

#[cfg(target_arch = "mips")]
mod mips_abi_witness_v1 {
    use super::ffi::{self, Emit, Packetizer, Response, Transport};
    use std::ffi::{c_int, c_long, c_uint, c_ulong, c_void};
    use std::marker::PhantomData;
    use std::mem::{align_of, offset_of, size_of};

    macro_rules! layout {
        ($t:ty, $size:expr, $align:expr) => {
            const _: () = assert!(size_of::<$t>() == $size);
            const _: () = assert!(align_of::<$t>() == $align);
        };
    }
    // Field type is fixed by an uncalled fn-pointer projection; width and
    // offset are then compared with the C witness M(...) rows.
    macro_rules! field {
        ($st:ty, $f:ident, $offset:expr, $ft:ty, $bytes:expr) => {
            const _: fn(&$st) -> &$ft = |s| &s.$f;
            const _: () = assert!(offset_of!($st, $f) == $offset);
            const _: () = assert!(size_of::<$ft>() == $bytes);
        };
    }

    // Scalars (C: CHAR_BIT8, int/long32, size_t/uintptr_t/uint32_t unsigned int).
    const _: PhantomData<c_int> = PhantomData::<i32>;
    const _: PhantomData<c_uint> = PhantomData::<u32>;
    const _: PhantomData<c_long> = PhantomData::<i32>;
    const _: PhantomData<c_ulong> = PhantomData::<u32>;
    const _: () = assert!(u8::BITS == 8 && usize::BITS == 32);
    layout!(c_int, 4, 4);
    layout!(c_uint, 4, 4);
    layout!(u8, 1, 1);
    layout!(u16, 2, 2);
    layout!(u32, 4, 4);
    layout!(u64, 8, 8);
    layout!(usize, 4, 4);
    layout!(*mut c_void, 4, 4);
    layout!(*const u8, 4, 4);
    layout!(*mut Packetizer, 4, 4);
    layout!(*mut Response, 4, 4);
    layout!(*mut Transport, 4, 4);

    // disc_pcm_emit and the nullable Option<Emit> passed to feed/finish.
    const _: PhantomData<Emit> =
        PhantomData::<unsafe extern "C" fn(*mut c_void, *const u8, usize, usize) -> c_int>;
    layout!(Emit, 4, 4);
    layout!(Option<Emit>, 4, 4);
    const _: () = assert!(unsafe { std::mem::transmute::<Option<Emit>, usize>(None) } == 0);
    const _: Emit = super::emit_wire;

    // struct disc_pcm_packetizer.
    layout!(Packetizer, 1412, 4);
    field!(Packetizer, carry, 0, [u8; 1404], 1404);
    field!(Packetizer, frames, 1404, usize, 4);
    field!(Packetizer, state, 1408, c_uint, 4);

    // struct disc_rtsp_response.
    layout!(Response, 36, 4);
    field!(Response, status_code, 0, u32, 4);
    field!(Response, cseq, 4, u32, 4);
    field!(Response, field_count, 8, u32, 4);
    field!(Response, content_length_present, 12, u8, 1);
    field!(Response, transport_present, 13, u8, 1);
    field!(Response, header_bytes, 16, usize, 4);
    field!(Response, body_length, 20, usize, 4);
    field!(Response, consumed, 24, usize, 4);
    field!(Response, transport_offset, 28, usize, 4);
    field!(Response, transport_length, 32, usize, 4);

    // struct disc_transport_value.
    layout!(Transport, 12, 4);
    field!(Transport, server_port, 0, u16, 2);
    field!(Transport, control_port, 2, u16, 2);
    field!(Transport, timing_port, 4, u16, 2);
    field!(Transport, mode_present, 6, u8, 1);
    field!(Transport, mode, 8, c_uint, 4);

    // Existing bridge constants named by C DISC_ALAC352_FRAMES/PCM_BYTES.
    const _: () = assert!(super::FRAMES == 352 && super::ALAC_PCM_BYTES == 1408);

    // The seven imported C functions; enum-returning ones return c_uint.
    const _: unsafe extern "C" fn(*const u8, usize, u32, *mut Response) -> c_uint =
        ffi::disc_rtsp_parse_response;
    const _: unsafe extern "C" fn(*const u8, usize, *mut Transport) -> c_uint =
        ffi::disc_transport_parse_value;
    const _: unsafe extern "C" fn(*mut Packetizer) -> c_uint = ffi::disc_pcm_begin;
    const _: unsafe extern "C" fn(*mut Packetizer, *const u8, usize, Option<Emit>, *mut c_void)
        -> c_uint = ffi::disc_pcm_feed;
    const _: unsafe extern "C" fn(*mut Packetizer) -> c_uint = ffi::disc_pcm_discard;
    const _: unsafe extern "C" fn(*mut Packetizer, Option<Emit>, *mut c_void) -> c_uint =
        ffi::disc_pcm_finish;
    const _: unsafe extern "C" fn(*const u8, usize, usize, u16, u32, u32, c_int, *mut u8, usize)
        -> usize = ffi::disc_rtp_audio_pack;
}
