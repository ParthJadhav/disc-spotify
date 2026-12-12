use std::ops::Deref;

use thiserror::Error;
pub use symphonia_format_ogg::{StrictEnvelope, StrictFailure, StrictWitness};

#[cfg(feature = "passthrough-decoder")]
mod passthrough_decoder;
#[cfg(feature = "passthrough-decoder")]
pub use passthrough_decoder::PassthroughDecoder;

mod symphonia_decoder;
pub use symphonia_decoder::SymphoniaDecoder;

#[derive(Error, Debug)]
pub enum DecoderError {
    #[error("Strict Ogg validation failed: {0:?}")]
    StrictOgg(StrictFailure),
    #[error("Decoder packet was malformed")]
    MalformedPacket,
    #[error("Generated decoder read failed")]
    FixtureRead,
    #[error("Decoder sample conversion failed")]
    SampleDecode,
    #[error("Passthrough Decoder Error: {0}")]
    PassthroughDecoder(String),
    #[error("Symphonia Decoder Error: {0}")]
    SymphoniaDecoder(String),
}

pub type DecoderResult<T> = Result<T, DecoderError>;

/// Closed public diagnostic categories: never preserve dynamic decoder error strings.
impl DecoderError {
    pub(crate) fn terminal_code(&self) -> u8 {
        match self {
            Self::StrictOgg(_) => 1,
            Self::MalformedPacket => 2,
            Self::FixtureRead => 3,
            Self::SampleDecode => 4,
            Self::PassthroughDecoder(_) => 5,
            Self::SymphoniaDecoder(_) => 6,
        }
    }
}

// Zero means absent. Codes are diagnostic data, never completion/admission decisions.
pub(crate) fn strict_failure_code(failure: Option<StrictFailure>) -> u8 {
    match failure {
        None => 0,
        Some(StrictFailure::InvalidLimits) => 1,
        Some(StrictFailure::InvalidGeneration) => 2,
        Some(StrictFailure::UnknownLength) => 3,
        Some(StrictFailure::UnsupportedCodec) => 4,
        Some(StrictFailure::UnsupportedLayout) => 5,
        Some(StrictFailure::Boundary) => 6,
        Some(StrictFailure::InvalidPage) => 7,
        Some(StrictFailure::Crc) => 8,
        Some(StrictFailure::MissingEos) => 9,
        Some(StrictFailure::TruncatedPage) => 10,
        Some(StrictFailure::Sequence) => 11,
        Some(StrictFailure::Continuation) => 12,
        Some(StrictFailure::Mapping) => 13,
        Some(StrictFailure::Granule) => 14,
        Some(StrictFailure::PacketBound) => 15,
        Some(StrictFailure::ResourceLimit) => 16,
        Some(StrictFailure::Io) => 17,
        Some(StrictFailure::Seek) => 18,
        Some(StrictFailure::Cancelled) => 19,
    }
}

/// Unqualified terminal observation, separate from DecoderStructuralEvidence.
/// Contains no track/file/native request IDs, selected serials, media or error text.
#[derive(Clone, Copy, Default)]
pub struct DecoderTerminalDiagnostic {
    pub available: bool,
    pub strict_mode: bool,
    pub witness_available: bool,
    pub bound_request_present: bool,
    pub bound_request_matches: bool,
    pub proof_epoch_nonzero: bool,
    pub witness_generation_matches: bool,
    pub complete_for_request: bool,
    pub decoder_error_code: u8,
    pub decoder_strict_failure_code: u8,
    pub witness_failure_code: u8,
    pub bytes_verified: Option<u64>,
    pub pages_verified: Option<u64>,
    pub packets_returned: Option<u64>,
    pub eos_granule: Option<u64>,
    pub eos_observed: bool,
    pub packet_queue_drained: bool,
    pub prefix_verified: bool,
    pub structurally_complete: bool,
    pub decoder_integrity_verified: bool,
    pub geometry_from_reader: bool,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub codec_start_ts: Option<u64>,
    pub codec_delay: Option<u32>,
    pub codec_padding: Option<u32>,
    pub codec_n_frames: Option<u64>,
    pub layout_diagnostic_available: bool,
    pub layout_site_code: Option<u8>,
    pub layout_page_bos: Option<bool>,
    pub layout_page_eos: Option<bool>,
    pub layout_serial_matches: Option<bool>,
    pub layout_page_end: Option<u64>,
    pub layout_declared_length: Option<u64>,
    pub tail_diagnostic_available: bool,
    pub tail_declared_bytes: Option<u8>,
    pub tail_read_bytes: Option<u8>,
    pub tail_read_code: Option<u8>,
    pub tail_content_code: Option<u8>,
    pub tail_eof_code: Option<u8>,
    pub envelope_profile_code: u8,
    pub source_span_length: Option<u64>,
    pub envelope_tail: Option<u8>,
    pub envelope_tail_verified: bool,
    pub source_eof_verified: bool,
}

#[derive(Error, Debug)]
pub enum AudioPacketError {
    #[error("Decoder Raw Error: Can't return Raw on Samples")]
    Raw,
    #[error("Decoder Samples Error: Can't return Samples on Raw")]
    Samples,
}

pub type AudioPacketResult<T> = Result<T, AudioPacketError>;

pub enum AudioPacket<'a> {
    /// Interleaved storage lent by the player for one synchronous sink write.
    Borrowed(&'a mut [f64]),
    Samples(Vec<f64>),
    Raw(Vec<u8>),
}

impl AudioPacket<'_> {
    pub(crate) fn samples_mut(&mut self) -> AudioPacketResult<&mut [f64]> {
        match self {
            Self::Borrowed(s) => Ok(s),
            Self::Samples(s) => Ok(s),
            Self::Raw(_) => Err(AudioPacketError::Raw),
        }
    }

    #[inline]
    pub fn samples(&self) -> AudioPacketResult<&[f64]> {
        match self {
            Self::Borrowed(s) => Ok(s),
            Self::Samples(s) => Ok(s),
            AudioPacket::Raw(_) => Err(AudioPacketError::Raw),
        }
    }

    #[inline]
    pub fn raw(&self) -> AudioPacketResult<&[u8]> {
        match self {
            AudioPacket::Raw(d) => Ok(d),
            Self::Borrowed(_) | Self::Samples(_) => Err(AudioPacketError::Samples),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Borrowed(s) => s.is_empty(),
            Self::Samples(s) => s.is_empty(),
            AudioPacket::Raw(d) => d.is_empty(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AudioPacketPosition {
    pub position_ms: u32,
    pub skipped: bool,
}

impl Deref for AudioPacketPosition {
    type Target = u32;
    fn deref(&self) -> &Self::Target {
        &self.position_ms
    }
}

/// Request-bound structural evidence from the opt-in strict container reader. This is not a
/// decoder-integrity or authenticity certificate. The reader sets structurally_complete only
/// after legal EOS, the selected source-span boundary and EOF proof, and draining its packet queue.
/// This does not authenticate the source or prove CDN bytes beyond its declared object size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecoderStructuralEvidence {
    pub play_request_id: u64,
    pub proof_epoch: u64,
    pub witness: StrictWitness,
}

impl DecoderStructuralEvidence {
    /// Natural exhaustion of a seeked suffix, not continuous-prefix decoding proof.
    /// Callers must additionally bind an actually successful explicit seek to this request.
    /// Strict seek replays/validates every page from BOS, including skipped packets;
    /// full declared span/EOF, legal EOS and actual packet queue drain remain mandatory.
    pub fn exhausted_after_seek_for(&self, play_request_id:u64)->bool {
        let w=&self.witness;
        play_request_id!=0 && self.play_request_id==play_request_id && self.proof_epoch!=0
            && w.generation==self.proof_epoch && w.bytes_verified>0 && w.pages_verified>0
            && w.packets_returned>0 && w.eos_granule.is_some() && w.eos_observed
            && w.packet_queue_drained && w.source_span_complete()
            && !w.decoder_integrity_verified && w.failure.is_none()
    }
    pub fn complete_for(&self, play_request_id: u64) -> bool {
        play_request_id != 0
            && self.play_request_id == play_request_id
            && self.proof_epoch != 0
            && self.witness.generation == self.proof_epoch
            && self.witness.bytes_verified != 0
            && self.witness.pages_verified != 0
            && self.witness.packets_returned != 0
            && self.witness.eos_granule.is_some()
            && self.witness.eos_observed
            && self.witness.packet_queue_drained
            && self.witness.prefix_verified
            && self.witness.structurally_complete
            && self.witness.source_span_complete()
            && !self.witness.decoder_integrity_verified
            && self.witness.failure.is_none()
    }
}

#[cfg(test)]
mod native_envelope_tests {
    use super::{DecoderStructuralEvidence, StrictEnvelope, StrictFailure, StrictWitness};

    fn complete() -> DecoderStructuralEvidence {
        DecoderStructuralEvidence {
            play_request_id: 7,
            proof_epoch: 2,
            witness: StrictWitness {
                generation: 2, bytes_verified: 100, pages_verified: 1,
                packets_returned: 1, selected_serial: 1, eos_granule: Some(10),
                eos_observed: true, packet_queue_drained: true, prefix_verified: true,
                structurally_complete: true, decoder_integrity_verified: false, failure: None,
                envelope_profile: StrictEnvelope::Exact, source_span_length: 100,
                envelope_tail: 0, envelope_tail_verified: true, source_eof_verified: true,
            },
        }
    }

    #[test]
    fn completion_requires_full_span_and_bound_generation() {
        let proof = complete();
        assert!(proof.complete_for(7));
        assert!(!proof.complete_for(0));
        assert!(!proof.complete_for(8));
        for change in 0..10 {
            let mut forged = proof;
            match change {
                0 => forged.witness.source_eof_verified = false,
                1 => forged.witness.envelope_tail_verified = false,
                2 => forged.witness.source_span_length = 101,
                3 => forged.witness.envelope_tail = 1,
                4 => forged.witness.generation = 1,
                5 => forged.proof_epoch = 0,
                6 => forged.witness.prefix_verified = false,
                7 => forged.witness.packet_queue_drained = false,
                8 => forged.witness.decoder_integrity_verified = true,
                _ => forged.witness.failure = Some(StrictFailure::UnsupportedLayout),
            }
            assert!(!forged.complete_for(7), "forged witness case {change}");
        }
    }

    #[test]
    fn native_completion_requires_the_named_alignment_geometry() {
        let mut proof = complete();
        proof.witness.envelope_profile = StrictEnvelope::SpotifyZeroAlign4V1;
        // Original prefix167 + Ogg100 =267, requiring exactly one alignment byte.
        proof.witness.envelope_tail = 1;
        proof.witness.source_span_length = 101;
        assert!(proof.complete_for(7));
        for change in 0..5 {
            let mut forged = proof;
            match change {
                0 => forged.witness.envelope_profile = StrictEnvelope::Exact,
                1 => forged.witness.envelope_tail = 2,
                2 => { forged.witness.envelope_tail = 2; forged.witness.source_span_length = 102; }
                3 => { forged.witness.bytes_verified = u64::MAX; forged.witness.source_span_length = u64::MAX; }
                _ => forged.witness.source_eof_verified = false,
            }
            assert!(!forged.complete_for(7), "native forged witness case {change}");
        }
    }
}

pub trait AudioDecoder {
    /// Called for every adopted playback request, including reuse of an existing decoder.
    fn bind_play_request(&mut self, _play_request_id: u64, position_ms: u32) -> DecoderResult<u32> {
        self.seek(position_ms)
    }
    fn structural_evidence(&self) -> Option<DecoderStructuralEvidence> {
        None
    }
    fn terminal_diagnostic(&self, _play_request_id: u64) -> DecoderTerminalDiagnostic {
        DecoderTerminalDiagnostic::default()
    }
    fn seek(&mut self, position_ms: u32) -> Result<u32, DecoderError>;
    fn next_packet(&mut self) -> DecoderResult<Option<(AudioPacketPosition, AudioPacket<'static>)>>;

    /// Decoders with owned packets (fixtures, passthrough) need no scratch space.
    fn next_packet_into<'a>(
        &mut self,
        _buffer: &'a mut Option<symphonia::core::audio::SampleBuffer<f64>>,
    ) -> DecoderResult<Option<(AudioPacketPosition, AudioPacket<'a>)>> {
        self.next_packet()
    }
}

impl From<DecoderError> for librespot_core::error::Error {
    fn from(err: DecoderError) -> Self {
        librespot_core::error::Error::aborted(err)
    }
}

impl From<symphonia::core::errors::Error> for DecoderError {
    fn from(err: symphonia::core::errors::Error) -> Self {
        Self::SymphoniaDecoder(err.to_string())
    }
}
