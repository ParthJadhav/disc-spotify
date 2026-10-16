//! AirPlay 1 sender session crypto for the local peer: RSA-OAEP(SHA-1) wrap of
//! a fresh AES-128 key, then packet-scoped AES-128-CBC over one ALAC payload.
//! Linux only, through the package's existing direct vendored `openssl`.
//! No socket, file, device, log, persistence, credential or RTP header access.
#![cfg(target_os = "linux")]

use openssl::cipher::Cipher;
use openssl::cipher_ctx::CipherCtx;
use openssl::encrypt::Encrypter;
use openssl::hash::MessageDigest;
use openssl::pkey::{PKey, Public};
use openssl::rsa::{Padding, Rsa};

pub(crate) const MAX_RECEIVER_PEM_LEN: usize = 4096;
pub(crate) const RSA_MODULUS_BITS: i32 = 2048;
/// Big-endian 65537, the AirPlay 1 receiver exponent.
pub(crate) const RSA_PUBLIC_EXPONENT: [u8; 3] = [0x01, 0x00, 0x01];
pub(crate) const WRAPPED_KEY_LEN: usize = 256;
pub(crate) const AES_KEY_LEN: usize = 16;
pub(crate) const AES_IV_LEN: usize = 16;
pub(crate) const FULL_PACKET_FRAMES: usize = 352;
pub(crate) const MIN_PAYLOAD_LEN: usize = 12;
pub(crate) const MAX_PAYLOAD_LEN: usize = 1412;
const BLOCK_LEN: usize = 16;
// `cipher_update` asserts output >= input + block size; 1408 + 16 fits.
const SCRATCH_LEN: usize = MAX_PAYLOAD_LEN + BLOCK_LEN;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CryptoError {
    PemTooLarge,
    PemArmor,
    PemParse,
    KeySize,
    KeyExponent,
    KeySetup,
    Entropy,
    KeyWrap,
    KeyWrapLength,
    CipherSetup,
    FrameCount,
    PayloadLength,
    RtpHeader,
    Poisoned,
    CipherUpdate,
    CipherLength,
    CipherFinal,
    Bounds,
}

impl CryptoError {
    /// Fixed labels only; no key, PEM, payload or OpenSSL queue text.
    pub(crate) fn diagnostic(self) -> (&'static str, &'static str) {
        ("airplay_crypto", match self {
            Self::PemTooLarge => "pem_too_large",
            Self::PemArmor => "pem_armor",
            Self::PemParse => "pem_parse",
            Self::KeySize => "key_size",
            Self::KeyExponent => "key_exponent",
            Self::KeySetup => "key_setup",
            Self::Entropy => "entropy",
            Self::KeyWrap => "key_wrap",
            Self::KeyWrapLength => "key_wrap_length",
            Self::CipherSetup => "cipher_setup",
            Self::FrameCount => "frame_count",
            Self::PayloadLength => "payload_length",
            Self::RtpHeader => "rtp_header",
            Self::Poisoned => "poisoned",
            Self::CipherUpdate => "cipher_update",
            Self::CipherLength => "cipher_length",
            Self::CipherFinal => "cipher_final",
            Self::Bounds => "bounds",
        })
    }
}

/// Chosen by the caller from the pinned receiver-key input. Never guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReceiverKeyEncoding {
    /// `-----BEGIN PUBLIC KEY-----`, SubjectPublicKeyInfo.
    Spki,
    /// `-----BEGIN RSA PUBLIC KEY-----`, PKCS#1 RSAPublicKey.
    Pkcs1,
}

impl ReceiverKeyEncoding {
    fn armor(self) -> (&'static [u8], &'static [u8]) {
        match self {
            Self::Spki => (b"-----BEGIN PUBLIC KEY-----", b"-----END PUBLIC KEY-----"),
            Self::Pkcs1 => (b"-----BEGIN RSA PUBLIC KEY-----", b"-----END RSA PUBLIC KEY-----"),
        }
    }
}

/// A checked 2048-bit, e = 65537 receiver public key. Public data, not a credential.
pub(crate) struct ReceiverKey {
    key: PKey<Public>,
}

impl ReceiverKey {
    pub(crate) fn from_pem(
        pem: &[u8],
        encoding: ReceiverKeyEncoding,
    ) -> Result<ReceiverKey, CryptoError> {
        check_armor(pem, encoding)?;
        let rsa = match encoding {
            ReceiverKeyEncoding::Spki => Rsa::public_key_from_pem(pem),
            ReceiverKeyEncoding::Pkcs1 => Rsa::public_key_from_pem_pkcs1(pem),
        }
        .map_err(|_| CryptoError::PemParse)?;
        if rsa.size() as usize != WRAPPED_KEY_LEN || rsa.n().num_bits() != RSA_MODULUS_BITS {
            return Err(CryptoError::KeySize);
        }
        if rsa.e().to_vec() != RSA_PUBLIC_EXPONENT {
            return Err(CryptoError::KeyExponent);
        }
        let key = PKey::from_rsa(rsa).map_err(|_| CryptoError::KeySetup)?;
        Ok(ReceiverKey { key })
    }
}

// One block, exactly the selected armour, base64 and line breaks only. This
// keeps OpenSSL from skipping to a later block and refuses PEM header lines
// (such as Proc-Type), which could otherwise reach a password callback.
fn check_armor(pem: &[u8], encoding: ReceiverKeyEncoding) -> Result<(), CryptoError> {
    if pem.len() > MAX_RECEIVER_PEM_LEN {
        return Err(CryptoError::PemTooLarge);
    }
    let (begin, end) = encoding.armor();
    let rest = pem.strip_prefix(begin).ok_or(CryptoError::PemArmor)?;
    let rest = strip_line_break_prefix(rest).ok_or(CryptoError::PemArmor)?;
    let rest = strip_line_break_suffix(rest).unwrap_or(rest);
    let body = rest.strip_suffix(end).ok_or(CryptoError::PemArmor)?;
    let base64_or_break = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'\r' | b'\n');
    if body.is_empty() || !body.iter().all(base64_or_break) {
        return Err(CryptoError::PemArmor);
    }
    Ok(())
}

fn strip_line_break_prefix(bytes: &[u8]) -> Option<&[u8]> {
    bytes.strip_prefix(b"\r\n").or_else(|| bytes.strip_prefix(b"\n"))
}

fn strip_line_break_suffix(bytes: &[u8]) -> Option<&[u8]> {
    bytes.strip_suffix(b"\r\n").or_else(|| bytes.strip_suffix(b"\n"))
}

/// Exact ALAC payload length for one independently framed packet:
/// 4N + 8 for a 1..351-frame partial packet, 1412 for a full 352-frame packet.
pub(crate) fn alac_payload_len(frames: usize) -> Result<usize, CryptoError> {
    match frames {
        1..FULL_PACKET_FRAMES => Ok(4 * frames + 8),
        FULL_PACKET_FRAMES => Ok(MAX_PAYLOAD_LEN),
        _ => Err(CryptoError::FrameCount),
    }
}

/// One encrypted payload, at most 1412 bytes, held inline without a heap buffer.
pub(crate) struct EncryptedPayload {
    bytes: [u8; MAX_PAYLOAD_LEN],
    len: usize,
}

impl EncryptedPayload {
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or(&[])
    }
}

/// One sender session. The raw AES key is not kept here after creation; the
/// OpenSSL context holds its key schedule. The wrapped key and IV are public
/// ANNOUNCE material. Neither is a Spotify credential.
pub(crate) struct Session {
    cbc: CipherCtx,
    iv: [u8; AES_IV_LEN],
    wrapped_key: [u8; WRAPPED_KEY_LEN],
    poisoned: bool,
}

impl Session {
    /// Fresh key and IV from OpenSSL's RAND. Call only from code dispatched by
    /// `startup::run` after entropy admission. RAND itself has no deadline.
    pub(crate) fn create(receiver: &ReceiverKey) -> Result<Session, CryptoError> {
        let mut key = [0u8; AES_KEY_LEN];
        fill_random(&mut key)?;
        let mut iv = [0u8; AES_IV_LEN];
        fill_random(&mut iv)?;
        assemble(receiver, &key, iv)
    }

    #[cfg(test)]
    fn with_fixed_material(
        receiver: &ReceiverKey,
        key: &[u8; AES_KEY_LEN],
        iv: [u8; AES_IV_LEN],
    ) -> Result<Session, CryptoError> {
        assemble(receiver, key, iv)
    }

    /// RSA-OAEP(SHA-1, MGF1-SHA-1, empty label) of the session AES key.
    pub(crate) fn wrapped_key(&self) -> &[u8; WRAPPED_KEY_LEN] {
        &self.wrapped_key
    }

    pub(crate) fn iv(&self) -> &[u8; AES_IV_LEN] {
        &self.iv
    }

    /// Encrypts one logical ALAC body (never an RTP packet). Structural ALAC
    /// validity is the framer's precondition; only the exact length is checked.
    /// Validation failures return before any cipher call and leave the session
    /// usable. Any OpenSSL failure poisons the session; callers disconnect.
    pub(crate) fn encrypt_alac_payload(
        &mut self,
        frames: usize,
        payload: &[u8],
    ) -> Result<EncryptedPayload, CryptoError> {
        if self.poisoned {
            return Err(CryptoError::Poisoned);
        }
        if payload.len() != alac_payload_len(frames)? {
            return Err(CryptoError::PayloadLength);
        }
        // RTP version 2 sets the top two bits to 10; the held framers start with 0x20.
        if payload.first().is_some_and(|b| b & 0xc0 == 0x80) {
            return Err(CryptoError::RtpHeader);
        }
        self.seal(payload)
    }

    // Any length 0..=1412: whole blocks CBC-encrypted from the session IV,
    // the 0..15-byte remainder copied unchanged.
    fn seal(&mut self, payload: &[u8]) -> Result<EncryptedPayload, CryptoError> {
        if self.poisoned {
            return Err(CryptoError::Poisoned);
        }
        if payload.len() > MAX_PAYLOAD_LEN {
            return Err(CryptoError::PayloadLength);
        }
        let whole = payload.len() - payload.len() % BLOCK_LEN;
        let (blocks, tail) = payload.split_at_checked(whole).ok_or(CryptoError::Bounds)?;
        let mut out = EncryptedPayload { bytes: [0; MAX_PAYLOAD_LEN], len: payload.len() };
        if !blocks.is_empty() {
            let mut scratch = [0u8; SCRATCH_LEN];
            if let Err(error) = self.encrypt_blocks(blocks, &mut scratch) {
                self.poisoned = true;
                return Err(error);
            }
            let sealed = scratch.get(..whole).ok_or(CryptoError::Bounds)?;
            out.bytes.get_mut(..whole).ok_or(CryptoError::Bounds)?.copy_from_slice(sealed);
        }
        out.bytes.get_mut(whole..payload.len()).ok_or(CryptoError::Bounds)?.copy_from_slice(tail);
        Ok(out)
    }

    fn encrypt_blocks(
        &mut self,
        blocks: &[u8],
        scratch: &mut [u8; SCRATCH_LEN],
    ) -> Result<(), CryptoError> {
        // Restart chaining from the session IV for every packet; the key
        // schedule set at creation is kept (key argument None).
        self.cbc.encrypt_init(None, None, Some(&self.iv)).map_err(|_| CryptoError::CipherSetup)?;
        self.cbc.set_padding(false);
        let written = self
            .cbc
            .cipher_update(blocks, Some(scratch.as_mut_slice()))
            .map_err(|_| CryptoError::CipherUpdate)?;
        if written != blocks.len() {
            return Err(CryptoError::CipherLength);
        }
        let rest = scratch.get_mut(written..).ok_or(CryptoError::Bounds)?;
        if self.cbc.cipher_final(rest).map_err(|_| CryptoError::CipherFinal)? != 0 {
            return Err(CryptoError::CipherLength);
        }
        Ok(())
    }
}

// The only producer of session key material. Private; production callers
// reach it only through `Session::create` with OpenSSL RAND bytes.
fn assemble(
    receiver: &ReceiverKey,
    key: &[u8; AES_KEY_LEN],
    iv: [u8; AES_IV_LEN],
) -> Result<Session, CryptoError> {
    let wrapped_key = wrap_key(&receiver.key, key)?;
    let mut cbc = CipherCtx::new().map_err(|_| CryptoError::CipherSetup)?;
    cbc.encrypt_init(Some(Cipher::aes_128_cbc()), Some(key), Some(&iv))
        .map_err(|_| CryptoError::CipherSetup)?;
    cbc.set_padding(false);
    if cbc.block_size() != BLOCK_LEN
        || cbc.key_length() != AES_KEY_LEN
        || cbc.iv_length() != AES_IV_LEN
    {
        return Err(CryptoError::CipherSetup);
    }
    Ok(Session { cbc, iv, wrapped_key, poisoned: false })
}

fn wrap_key(
    receiver: &PKey<Public>,
    key: &[u8; AES_KEY_LEN],
) -> Result<[u8; WRAPPED_KEY_LEN], CryptoError> {
    let mut encrypter = Encrypter::new(receiver).map_err(|_| CryptoError::KeyWrap)?;
    // Padding first: OpenSSL accepts OAEP digests only on an OAEP context.
    encrypter.set_rsa_padding(Padding::PKCS1_OAEP).map_err(|_| CryptoError::KeyWrap)?;
    encrypter.set_rsa_oaep_md(MessageDigest::sha1()).map_err(|_| CryptoError::KeyWrap)?;
    encrypter.set_rsa_mgf1_md(MessageDigest::sha1()).map_err(|_| CryptoError::KeyWrap)?;
    // No label is set: OpenSSL's default OAEP label is empty.
    if encrypter.encrypt_len(key).map_err(|_| CryptoError::KeyWrap)? != WRAPPED_KEY_LEN {
        return Err(CryptoError::KeyWrapLength);
    }
    let mut wrapped = [0u8; WRAPPED_KEY_LEN];
    // The OAEP seed is drawn from OpenSSL RAND inside this call.
    if encrypter.encrypt(key, &mut wrapped).map_err(|_| CryptoError::KeyWrap)? != WRAPPED_KEY_LEN {
        return Err(CryptoError::KeyWrapLength);
    }
    Ok(wrapped)
}

fn fill_random(buf: &mut [u8]) -> Result<(), CryptoError> {
    #[cfg(test)]
    {
        if random_fault::take() {
            return Err(CryptoError::Entropy);
        }
    }
    openssl::rand::rand_bytes(buf).map_err(|_| CryptoError::Entropy)
}

/// Test-only, per-thread failure of the Nth session random fill. It does not
/// replace or reseed OpenSSL RAND; a fault returns before RAND is called.
#[cfg(test)]
mod random_fault {
    use std::cell::Cell;

    thread_local! {
        static FAIL_AFTER: Cell<Option<u32>> = const { Cell::new(None) };
    }

    /// Fail the fill after `successful_fills` more successful fills (0 = key, 1 = IV).
    pub(super) fn arm(successful_fills: u32) {
        FAIL_AFTER.with(|cell| cell.set(Some(successful_fills)));
    }

    /// Returns true if an armed fault was never reached.
    pub(super) fn disarm() -> bool {
        FAIL_AFTER.with(|cell| cell.replace(None).is_some())
    }

    pub(super) fn take() -> bool {
        FAIL_AFTER.with(|cell| match cell.get() {
            Some(0) => {
                cell.set(None);
                true
            }
            Some(remaining) => {
                cell.set(Some(remaining - 1));
                false
            }
            None => false,
        })
    }
}

// Prepared, unrun. Root places the file at `airplay_crypto/fixture_cases.rs`.
#[cfg(test)]
mod fixture_cases;
