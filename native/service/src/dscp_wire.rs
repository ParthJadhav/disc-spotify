//! DSCP v2 framing between the native service (the client, audio_transport.rs) and the audio helper (the server,
//! helper/src/bridge.rs). The helper includes this file by path, so both ends read one definition.
pub const HEADER: usize = 12;
/// The largest DATA payload: 1024 interleaved 16-bit stereo frames.
pub const PCM_BYTES: usize = 4096;
pub const START: u8 = 1;
pub const DATA: u8 = 2;
pub const FLUSH: u8 = 3;
pub const STOP: u8 = 4;
/// "DSCP", version 2, the opcode (| 0x80 for the helper's ACK), two zero bytes, then the payload length (LE u32).
pub fn header(op: u8, length: usize) -> [u8; HEADER] {
    let mut h = [b'D', b'S', b'C', b'P', 2, op, 0, 0, 0, 0, 0, 0];
    h[8..].copy_from_slice(&(length as u32).to_le_bytes());
    h
}
