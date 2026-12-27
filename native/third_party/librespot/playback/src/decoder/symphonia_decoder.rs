use std::{io, time::Duration};

use symphonia::core::{
    audio::SampleBuffer,
    codecs::{Decoder, DecoderOptions},
    errors::Error,
    formats::{FormatOptions, SeekMode, SeekTo},
    io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions},
    meta::{Metadata, MetadataOptions, StandardTagKey, Value},
    probe::{Hint, ProbeResult},
};

use symphonia_format_ogg::{StrictEnvelope, StrictFailure, StrictLimits, StrictOggReader};

use super::{AudioDecoder, AudioPacket, AudioPacketPosition, DecoderError, DecoderResult,
    DecoderStructuralEvidence, DecoderTerminalDiagnostic, strict_failure_code};

use crate::{NUM_CHANNELS, PAGES_PER_MS, SAMPLE_RATE, player::NormalisationData, symphonia_util};

enum Demux {
    Tolerant(ProbeResult),
    Strict {
        reader: StrictOggReader,
        proof_epoch: u64,
        bound_request: Option<u64>,
        failure: Option<StrictDecoderFailure>,
    },
}

#[derive(Clone, Copy)]
enum StrictDecoderFailure {
    Container(StrictFailure),
    Packet,
    Sample,
}
impl StrictDecoderFailure {
    fn error(self) -> DecoderError {
        match self {
            Self::Container(failure) => DecoderError::StrictOgg(failure),
            Self::Packet => DecoderError::MalformedPacket,
            Self::Sample => DecoderError::SampleDecode,
        }
    }
}

impl Demux {
    fn latest_metadata(&mut self) -> Option<Metadata<'_>> {
        match self {
            Self::Tolerant(probe) => symphonia_util::get_latest_metadata(probe),
            Self::Strict { reader, .. } => {
                let mut metadata = reader.metadata()?;
                let _ = metadata.skip_to_latest();
                Some(metadata)
            }
        }
    }

    fn reject_decode(&mut self, reason: StrictDecoderFailure) {
        if let Self::Strict { bound_request, failure, .. } = self {
            *bound_request = None;
            *failure = Some(reason);
        }
    }
}

pub struct SymphoniaDecoder {
    demux: Demux,
    decoder: Box<dyn Decoder>,
    sample_buffer: Option<SampleBuffer<f64>>,
}

#[derive(Default)]
pub(crate) struct LocalFileMetadata {
    pub name: Option<String>,
    pub language: Option<String>,
    pub album: Option<String>,
    pub artists: Option<String>,
    pub album_artists: Option<String>,
    pub number: Option<u32>,
    pub disc_number: Option<u32>,
}

impl SymphoniaDecoder {
    pub fn new<R>(input: R, hint: Hint) -> DecoderResult<Self>
    where
        R: MediaSource + 'static,
    {
        let mss_opts = MediaSourceStreamOptions {
            buffer_len: librespot_audio::AudioFetchParams::get().minimum_download_size,
        };
        let mss = MediaSourceStream::new(Box::new(input), mss_opts);

        let format_opts = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let metadata_opts: MetadataOptions = Default::default();

        let probe_result =
            symphonia::default::get_probe().format(&hint, mss, &format_opts, &metadata_opts)?;

        let format = &probe_result.format;

        let track = format.default_track().ok_or_else(|| {
            DecoderError::SymphoniaDecoder("Could not retrieve default track".into())
        })?;

        let decoder_opts: DecoderOptions = Default::default();

        let decoder = symphonia::default::get_codecs().make(&track.codec_params, &decoder_opts)?;

        let rate = decoder.codec_params().sample_rate.ok_or_else(|| {
            DecoderError::SymphoniaDecoder("Could not retrieve sample rate".into())
        })?;

        // TODO: The official client supports local files with sample rates other than 44,100 kHz.
        // To play these accurately, we need to either resample the input audio, or introduce a way
        // to change the player's current sample rate (likely by closing and re-opening the sink
        // with new parameters).
        if rate != SAMPLE_RATE {
            return Err(DecoderError::SymphoniaDecoder(format!(
                "Unsupported sample rate: {rate}"
            )));
        }

        let channels = decoder.codec_params().channels.ok_or_else(|| {
            DecoderError::SymphoniaDecoder("Could not retrieve channel configuration".into())
        })?;
        if channels.count() != NUM_CHANNELS as usize {
            return Err(DecoderError::SymphoniaDecoder(format!(
                "Unsupported number of channels: {channels}"
            )));
        }

        Ok(Self {
            demux: Demux::Tolerant(probe_result),
            decoder,
            // We set the sample buffer when decoding the first full packet,
            // whose duration is also the ideal sample buffer size.
            sample_buffer: None,
        })
    }

    /// Opt-in remote Vorbis path. No tolerant probing, resynchronization, or EOF substitution.
    pub fn new_strict<R>(input: R) -> DecoderResult<Self>
    where
        R: MediaSource + 'static,
    {
        Self::new_strict_envelope(input, StrictEnvelope::Exact)
    }

    /// Explicit keyed Spotify streaming path; never selected by an environment variable.
    pub(crate) fn new_native_spotify_stream<R>(input: R) -> DecoderResult<Self>
    where
        R: MediaSource + 'static,
    {
        Self::new_strict_envelope(input, StrictEnvelope::SpotifyZeroAlign4V1)
    }

    fn new_strict_envelope<R>(input: R, envelope: StrictEnvelope) -> DecoderResult<Self>
    where
        R: MediaSource + 'static,
    {
        let mss = MediaSourceStream::new(Box::new(input), MediaSourceStreamOptions {
            buffer_len: librespot_audio::AudioFetchParams::get().minimum_download_size,
        });
        let options = FormatOptions { enable_gapless: true, ..Default::default() };
        let reader = match envelope {
            StrictEnvelope::Exact => StrictOggReader::try_new(mss, &options, 1, StrictLimits::default()),
            StrictEnvelope::SpotifyZeroAlign4V1 => StrictOggReader::try_new_spotify_zero_align4_v1(mss, &options, 1, StrictLimits::default()),
        }.map_err(DecoderError::StrictOgg)?;
        let track = reader.tracks().first()
            .ok_or(DecoderError::StrictOgg(StrictFailure::Mapping))?;
        let decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|_| DecoderError::StrictOgg(StrictFailure::UnsupportedCodec))?;
        if decoder.codec_params().sample_rate != Some(SAMPLE_RATE)
            || decoder.codec_params().channels.map(|c| c.count()) != Some(NUM_CHANNELS as usize)
        {
            return Err(DecoderError::StrictOgg(StrictFailure::UnsupportedCodec));
        }
        Ok(Self {
            demux: Demux::Strict { reader, proof_epoch: 1, bound_request: None, failure: None },
            decoder,
            sample_buffer: None,
        })
    }

    // Invalidate before *any* validation, including reader validation that can reject without
    // changing its witness. A failed attempt can never expose the previous generation's proof.
    fn strict_seek(&mut self, position_ms: u32, request: Option<u64>) -> DecoderResult<u32> {
        let seeked = match &mut self.demux {
            Demux::Strict { reader, proof_epoch, bound_request, failure } => {
                *bound_request = None;
                *failure = Some(StrictDecoderFailure::Container(StrictFailure::Seek));
                let epoch = proof_epoch.checked_add(1)
                    .ok_or(DecoderError::StrictOgg(StrictFailure::InvalidGeneration))?;
                *proof_epoch = epoch;
                if request == Some(0) {
                    *failure = Some(StrictDecoderFailure::Container(StrictFailure::InvalidGeneration));
                    return Err(DecoderError::StrictOgg(StrictFailure::InvalidGeneration));
                }
                let result = reader.seek(SeekMode::Accurate, SeekTo::Time {
                    time: Duration::from_millis(position_ms.into()).into(), track_id: None,
                }, epoch);
                match result {
                    Ok(seeked) => {
                        *bound_request = request;
                        *failure = None;
                        seeked
                    }
                    Err(reason) => {
                        *failure = Some(StrictDecoderFailure::Container(reason));
                        return Err(DecoderError::StrictOgg(reason));
                    }
                }
            }
            Demux::Tolerant(_) => unreachable!("strict seek requires strict demux"),
        };
        self.decoder.reset();
        self.sample_buffer = None;
        Ok(self.ts_to_ms(seeked.actual_ts))
    }

    pub fn normalisation_data(&mut self) -> Option<NormalisationData> {
        let metadata = self.demux.latest_metadata()?;
        let tags = metadata.current()?.tags();

        if tags.is_empty() {
            None
        } else {
            let mut data = NormalisationData::default();

            for tag in tags {
                if let Value::Float(value) = tag.value {
                    match tag.std_key {
                        Some(StandardTagKey::ReplayGainAlbumGain) => data.album_gain_db = value,
                        Some(StandardTagKey::ReplayGainAlbumPeak) => data.album_peak = value,
                        Some(StandardTagKey::ReplayGainTrackGain) => data.track_gain_db = value,
                        Some(StandardTagKey::ReplayGainTrackPeak) => data.track_peak = value,
                        _ => (),
                    }
                }
            }

            Some(data)
        }
    }

    pub(crate) fn local_file_metadata(&mut self) -> Option<LocalFileMetadata> {
        let metadata = self.demux.latest_metadata()?;
        let tags = metadata.current()?.tags();
        let mut metadata = LocalFileMetadata::default();

        for tag in tags {
            if let Value::String(value) = &tag.value {
                match tag.std_key {
                    // We could possibly use mem::take here to avoid cloning, but that risks leaving
                    // the audio item metadata in a bad state.
                    Some(StandardTagKey::TrackTitle) => metadata.name = Some(value.clone()),
                    Some(StandardTagKey::Language) => metadata.language = Some(value.clone()),
                    Some(StandardTagKey::Artist) => metadata.artists = Some(value.clone()),
                    Some(StandardTagKey::AlbumArtist) => {
                        metadata.album_artists = Some(value.clone())
                    }
                    Some(StandardTagKey::Album) => metadata.album = Some(value.clone()),
                    Some(StandardTagKey::TrackNumber) => {
                        metadata.number = match value.parse::<u32>() {
                            Ok(value) => Some(value),
                            Err(e) => {
                                warn!(
                                    "Failed to parse local file's track number tag '{value}': {e}"
                                );
                                None
                            }
                        }
                    }
                    Some(StandardTagKey::DiscNumber) => {
                        metadata.disc_number = match value.parse::<u32>() {
                            Ok(value) => Some(value),
                            Err(e) => {
                                warn!(
                                    "Failed to parse local file's disc number tag '{value}': {e}"
                                );
                                None
                            }
                        }
                    }
                    _ => (),
                }
            } else if let Value::UnsignedInt(value) = &tag.value {
                match tag.std_key {
                    Some(StandardTagKey::TrackNumber) => metadata.number = Some(*value as u32),
                    Some(StandardTagKey::DiscNumber) => metadata.disc_number = Some(*value as u32),
                    _ => (),
                }
            } else if let Value::SignedInt(value) = &tag.value {
                match tag.std_key {
                    Some(StandardTagKey::TrackNumber) => metadata.number = Some(*value as u32),
                    Some(StandardTagKey::DiscNumber) => metadata.disc_number = Some(*value as u32),
                    _ => (),
                }
            }
        }

        Some(metadata)
    }

    #[inline]
    fn ts_to_ms(&self, ts: u64) -> u32 {
        match self.decoder.codec_params().time_base {
            Some(time_base) => {
                let time = Duration::from(time_base.calc_time(ts));
                time.as_millis() as u32
            }
            // Fallback in the unexpected case that the format has no base time set.
            None => (ts as f64 * PAGES_PER_MS) as u32,
        }
    }
}

impl AudioDecoder for SymphoniaDecoder {
    fn bind_play_request(&mut self, play_request_id: u64, position_ms: u32) -> DecoderResult<u32> {
        if matches!(&self.demux, Demux::Strict { .. }) {
            self.strict_seek(position_ms, Some(play_request_id))
        } else {
            self.seek(position_ms)
        }
    }

    fn structural_evidence(&self) -> Option<DecoderStructuralEvidence> {
        match &self.demux {
            Demux::Strict { reader, proof_epoch, bound_request: Some(id), failure: None } => {
                let witness = reader.witness();
                if !witness.eos_observed || !witness.packet_queue_drained {
                    return None;
                }
                Some(DecoderStructuralEvidence {
                    play_request_id: *id, proof_epoch: *proof_epoch, witness,
                })
            }
            _ => None,
        }
    }

    fn terminal_diagnostic(&self, play_request_id: u64) -> DecoderTerminalDiagnostic {
        let reader_params = match &self.demux {
            Demux::Strict { reader, .. } => reader.tracks().first().map(|track| &track.codec_params),
            _ => None,
        };
        let params = reader_params.unwrap_or_else(|| self.decoder.codec_params());
        let mut snapshot = DecoderTerminalDiagnostic {
            available: true,
            geometry_from_reader: reader_params.is_some(),
            sample_rate: params.sample_rate,
            channels: params.channels.and_then(|channels| u32::try_from(channels.count()).ok()),
            codec_start_ts: Some(params.start_ts),
            codec_delay: params.delay,
            codec_padding: params.padding,
            codec_n_frames: params.n_frames,
            ..DecoderTerminalDiagnostic::default()
        };
        if let Demux::Strict { reader, proof_epoch, bound_request, failure } = &self.demux {
            // Retain diagnostics even when a strict failure intentionally suppresses proof.
            let witness = reader.witness();
            snapshot.envelope_profile_code = match witness.envelope_profile {
                StrictEnvelope::Exact => 1,
                StrictEnvelope::SpotifyZeroAlign4V1 => 2,
            };
            snapshot.source_span_length = Some(witness.source_span_length);
            snapshot.envelope_tail = Some(witness.envelope_tail);
            snapshot.envelope_tail_verified = witness.envelope_tail_verified;
            snapshot.source_eof_verified = witness.source_eof_verified;
            if let Some((site, bos, eos, serial_matches, page_end, length)) = reader.layout_diagnostic() {
                snapshot.layout_diagnostic_available = true;
                snapshot.layout_site_code = Some(site);
                snapshot.layout_page_bos = Some(bos);
                snapshot.layout_page_eos = Some(eos);
                snapshot.layout_serial_matches = Some(serial_matches);
                snapshot.layout_page_end = Some(page_end);
                snapshot.layout_declared_length = Some(length);
            }
            if let Some((declared, read, read_code, content, eof)) = reader.tail_diagnostic() {
                snapshot.tail_diagnostic_available = true;
                snapshot.tail_declared_bytes = Some(declared);
                snapshot.tail_read_bytes = Some(read);
                snapshot.tail_read_code = Some(read_code);
                snapshot.tail_content_code = Some(content);
                snapshot.tail_eof_code = Some(eof);
            }
            snapshot.strict_mode = true;
            snapshot.witness_available = true;
            snapshot.bound_request_present = bound_request.is_some();
            snapshot.bound_request_matches = play_request_id != 0 && *bound_request == Some(play_request_id);
            snapshot.proof_epoch_nonzero = *proof_epoch != 0;
            snapshot.witness_generation_matches = witness.generation == *proof_epoch;
            snapshot.complete_for_request = self.structural_evidence().is_some_and(|proof| proof.complete_for(play_request_id));
            if let Some(reason) = failure {
                let error = reason.error();
                snapshot.decoder_error_code = error.terminal_code();
                if let DecoderError::StrictOgg(failure) = error {
                    snapshot.decoder_strict_failure_code = strict_failure_code(Some(failure));
                }
            }
            snapshot.witness_failure_code = strict_failure_code(witness.failure);
            snapshot.bytes_verified = Some(witness.bytes_verified);
            snapshot.pages_verified = Some(witness.pages_verified);
            snapshot.packets_returned = Some(witness.packets_returned);
            snapshot.eos_granule = witness.eos_granule;
            snapshot.eos_observed = witness.eos_observed;
            snapshot.packet_queue_drained = witness.packet_queue_drained;
            snapshot.prefix_verified = witness.prefix_verified;
            snapshot.structurally_complete = witness.structurally_complete;
            snapshot.decoder_integrity_verified = witness.decoder_integrity_verified;
        }
        snapshot
    }

    fn seek(&mut self, position_ms: u32) -> Result<u32, DecoderError> {
        if let Demux::Strict { bound_request, .. } = &self.demux {
            let request = *bound_request;
            return self.strict_seek(position_ms, request);
        }
        // "Saturate" the position_ms to the duration of the track if it exceeds it.
        let mut target = Duration::from_millis(position_ms.into());
        let codec_params = self.decoder.codec_params();
        if let (Some(time_base), Some(n_frames)) = (codec_params.time_base, codec_params.n_frames) {
            let duration = Duration::from(time_base.calc_time(n_frames));
            if target > duration {
                target = duration;
            }
        }

        // `track_id: None` implies the default track ID (of the container, not of Spotify).
        let probe = match &mut self.demux {
            Demux::Tolerant(probe) => probe,
            Demux::Strict { .. } => unreachable!("strict seek handled above"),
        };
        let seeked_to_ts = probe.format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time: target.into(),
                track_id: None,
            },
        )?;

        // Seeking is a `FormatReader` operation, so the decoder cannot reliably
        // know when a seek took place. Reset it to avoid audio glitches.
        self.decoder.reset();

        Ok(self.ts_to_ms(seeked_to_ts.actual_ts))
    }

    fn next_packet(&mut self) -> DecoderResult<Option<(AudioPacketPosition, AudioPacket<'static>)>> {
        let mut buffer = self.sample_buffer.take();
        let result = self.decode_into(&mut buffer).map(|packet| {
            packet.map(|(pos, samples)| (pos, AudioPacket::Samples(samples.to_vec())))
        });
        self.sample_buffer = buffer;
        result
    }

    fn next_packet_into<'a>(
        &mut self,
        buffer: &'a mut Option<SampleBuffer<f64>>,
    ) -> DecoderResult<Option<(AudioPacketPosition, AudioPacket<'a>)>> {
        Ok(self.decode_into(buffer)?.map(|(pos, samples)| (pos, AudioPacket::Borrowed(samples))))
    }
}

impl SymphoniaDecoder {
    fn decode_into<'a>(
        &mut self,
        buffer: &'a mut Option<SampleBuffer<f64>>,
    ) -> DecoderResult<Option<(AudioPacketPosition, &'a mut [f64])>> {
        let skipped = false;

        {
            let packet = match &mut self.demux {
                Demux::Tolerant(probe) => match probe.format.next_packet() {
                    Ok(packet) => packet,
                    Err(Error::IoError(err)) => {
                        if err.kind() == io::ErrorKind::UnexpectedEof {
                            return Ok(None);
                        }
                        return Err(DecoderError::SymphoniaDecoder(err.to_string()));
                    }
                    Err(err) => return Err(err.into()),
                },
                Demux::Strict { reader, bound_request, failure, .. } => {
                    if let Some(reason) = *failure { return Err(reason.error()); }
                    match reader.next_packet() {
                        Ok(Some(packet)) => packet,
                        Ok(None) => {
                            let witness = reader.witness();
                            if !witness.eos_observed || !witness.packet_queue_drained
                                || witness.eos_granule.is_none() || witness.failure.is_some()
                            {
                                *bound_request = None;
                                *failure = Some(StrictDecoderFailure::Container(StrictFailure::MissingEos));
                                return Err(DecoderError::StrictOgg(StrictFailure::MissingEos));
                            }
                            return Ok(None);
                        }
                        Err(reason) => {
                            *bound_request = None;
                            *failure = Some(StrictDecoderFailure::Container(reason));
                            return Err(DecoderError::StrictOgg(reason));
                        }
                    }
                }
            };

            let position_ms = self.ts_to_ms(packet.ts());
            let packet_position = AudioPacketPosition {
                position_ms,
                skipped,
            };

            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    // A new stream can have larger packets than the previous one.
                    let spec = *decoded.spec();
                    let required = decoded.frames() * spec.channels.count();
                    if buffer.as_ref().is_some_and(|b| b.capacity() < required) {
                        *buffer = None;
                    }
                    let storage = buffer.get_or_insert_with(|| {
                        SampleBuffer::new(decoded.capacity() as u64, spec)
                    });
                    storage.copy_interleaved_ref(decoded);
                    Ok(Some((packet_position, storage.samples_mut())))
                }
                Err(Error::DecodeError(_)) => {
                    self.demux.reject_decode(StrictDecoderFailure::Packet);
                    return Err(DecoderError::MalformedPacket);
                }
                Err(_) => {
                    self.demux.reject_decode(StrictDecoderFailure::Sample);
                    return Err(DecoderError::SampleDecode);
                }
            }
        }
    }
}

#[cfg(test)]
mod native_envelope_tests {
    use super::{AudioDecoder, AudioPacket, DecoderError, DecoderResult, StrictEnvelope,
        StrictFailure, SymphoniaDecoder};
    use std::io::Cursor;

    const RAW: &[u8] = include_bytes!("../../../../fixtures/highpacket.ogg");

    mod long_seek { use symphonia::core; include!("../../../../fixtures/long_seek.rs"); }

    #[test]
    fn long_track_seek_and_initial_position_restore_decode_at_ninety_percent() {
        for seed in [include_bytes!("../../../../fixtures/seek-160k.ogg").as_slice(),
            include_bytes!("../../../../fixtures/seek-320k.ogg").as_slice()] {
            for seconds in [240,720] {
                let (bytes,end)=long_seek::long_track(seed,seconds);
                let target=(end*9/10*1000/44100) as u32;
                for restore in [false,true] {
                    let mut decoder=SymphoniaDecoder::new_strict(Cursor::new(bytes.clone())).unwrap();
                    let actual=if restore {
                        // Same binding operation used by Player's initial-position load.
                        decoder.bind_play_request(17,target).unwrap()
                    } else {
                        decoder.bind_play_request(17,0).unwrap();
                        decoder.next_packet().unwrap().unwrap();
                        decoder.seek(target).unwrap()
                    };
                    assert!(actual<=target&&target-actual<30);
                    // Vorbis needs one overlap packet after the decoder reset.
                    let mut samples=0;
                    for _ in 0..2 {
                        let (position,packet)=decoder.next_packet().unwrap().unwrap();
                        assert!(position.position_ms<=target+60);
                        samples+=packet.samples().unwrap().len();
                    }
                    assert!(samples>0);
                    assert!(decoder.structural_evidence().is_none());
                }
            }
        }
    }

    #[test]
    fn native_forward_and_reverse_seeks_match_full_replay_pcm_and_evidence() {
        for seed in [include_bytes!("../../../../fixtures/seek-160k.ogg").as_slice(),
            include_bytes!("../../../../fixtures/seek-320k.ogg").as_slice()] {
            let (bytes, _) = long_seek::long_track(seed, 32);
            let mut replay = SymphoniaDecoder::new_strict(Cursor::new(bytes.clone())).unwrap();
            let mut native = SymphoniaDecoder::new_native_spotify_stream(Cursor::new(bytes)).unwrap();
            replay.bind_play_request(17, 0).unwrap();
            native.bind_play_request(17, 0).unwrap();
            for target in [16000, 23000, 6000, 27000, 31000] {
                assert_eq!(native.seek(target).unwrap(), replay.seek(target).unwrap());
                assert!(native.structural_evidence().is_none());
                for _ in 0..4 {
                    let (position, packet) = native.next_packet().unwrap().unwrap();
                    let (reference, expected) = replay.next_packet().unwrap().unwrap();
                    assert_eq!(position.position_ms, reference.position_ms);
                    assert_eq!(packet.samples().unwrap(), expected.samples().unwrap());
                }
            }
            assert_eq!(drain(&mut native).unwrap(), drain(&mut replay).unwrap());
            let proof = native.structural_evidence().unwrap();
            assert!(proof.exhausted_after_seek_for(17));
            assert!(!proof.complete_for(17) && !proof.exhausted_after_seek_for(18));
            assert_eq!(proof.proof_epoch, replay.structural_evidence().unwrap().proof_epoch);
        }
    }

    #[test]
    fn interleaved_samples_reuse_storage_and_preserve_pcm() {
        use symphonia::core::audio::{Layout, SampleBuffer, SignalSpec};
        // Start with too little space to exercise growth on a stream change.
        let spec = SignalSpec::new_with_layout(44_100, Layout::Stereo);
        let mut buffer = Some(SampleBuffer::new(1, spec));
        for seed in [include_bytes!("../../../../fixtures/seek-160k.ogg").as_slice(),
            include_bytes!("../../../../fixtures/seek-320k.ogg").as_slice(), RAW] {
            let mut decoder = SymphoniaDecoder::new_strict(Cursor::new(seed.to_vec())).unwrap();
            let mut reference = SymphoniaDecoder::new_strict(Cursor::new(seed.to_vec())).unwrap();
            decoder.bind_play_request(17, 0).unwrap();
            reference.bind_play_request(17, 0).unwrap();
            let mut packets = 0;
            let mut previous = None;
            while let Some((position, mut packet)) = decoder.next_packet_into(&mut buffer).unwrap() {
                let (expected_pos, expected) = reference.next_packet().unwrap().unwrap();
                assert_eq!(position.position_ms, expected_pos.position_ms);
                assert_eq!(position.skipped, expected_pos.skipped);
                assert_eq!(packet.samples().unwrap(), expected.samples().unwrap());
                assert!(matches!(packet, AudioPacket::Borrowed(_)));
                assert!(packet.raw().is_err());
                if packet.is_empty() { continue; }
                packets += 1;
                let data = packet.samples_mut().unwrap();
                let ptr = data.as_ptr();
                // Simulate the player applying gain. Even short packets must overwrite it.
                data.fill(f64::NAN);
                assert_eq!(ptr, buffer.as_ref().unwrap().samples().as_ptr());
                if let Some(last) = previous.replace(ptr) {
                    assert_eq!(ptr, last);
                }
            }
            assert!(packets > 80);
            assert!(reference.next_packet().unwrap().is_none());
            assert!(decoder.structural_evidence().unwrap().complete_for(17));

            assert_eq!(decoder.seek(500).unwrap(), reference.seek(500).unwrap());
            assert!(decoder.structural_evidence().is_none());
            for _ in 0..3 {
                let (position, packet) = decoder.next_packet_into(&mut buffer).unwrap().unwrap();
                let (expected_pos, expected) = reference.next_packet().unwrap().unwrap();
                assert_eq!(position.position_ms, expected_pos.position_ms);
                assert_eq!(packet.samples().unwrap(), expected.samples().unwrap());
            }
        }
    }

    fn aligned_bytes() -> (Vec<u8>, u8) {
        // The decoder receives the full post-prefix span, as in the remote Subfile.
        let tail = ((4 - (167 + RAW.len()) % 4) % 4) as u8;
        assert!(tail > 0, "this unchanged fixture must exercise a nonempty envelope");
        let mut bytes = RAW.to_vec();
        bytes.resize(bytes.len() + usize::from(tail), 0);
        (bytes, tail)
    }

    fn drain(decoder: &mut SymphoniaDecoder) -> DecoderResult<Vec<f64>> {
        let mut samples = Vec::new();
        for _ in 0..1_000_001 {
            match decoder.next_packet()? {
                None => return Ok(samples),
                Some((_, packet)) => samples.extend_from_slice(packet.samples().unwrap()),
            }
        }
        panic!("generated fixture exceeded the strict packet bound");
    }

    #[test]
    fn native_envelope_preserves_decoded_samples_and_rebind_proof() {
        let mut exact = SymphoniaDecoder::new_strict(Cursor::new(RAW.to_vec())).unwrap();
        exact.bind_play_request(7, 0).unwrap();
        let expected = drain(&mut exact).unwrap();
        assert!(!expected.is_empty());
        let exact_proof = exact.structural_evidence().unwrap();
        assert!(exact_proof.complete_for(7));
        assert_eq!(exact_proof.witness.envelope_profile, StrictEnvelope::Exact);
        assert_eq!(exact_proof.witness.source_span_length, RAW.len() as u64);
        assert_eq!(exact_proof.witness.envelope_tail, 0);

        let (bytes, tail) = aligned_bytes();
        let span_length = bytes.len() as u64;
        let mut native = SymphoniaDecoder::new_native_spotify_stream(Cursor::new(bytes)).unwrap();
        native.bind_play_request(7, 0).unwrap();
        assert_eq!(drain(&mut native).unwrap(), expected);
        let first = native.structural_evidence().unwrap();
        assert!(first.complete_for(7));
        assert_eq!(first.witness.envelope_profile, StrictEnvelope::SpotifyZeroAlign4V1);
        assert_eq!(first.witness.source_span_length, span_length);
        assert_eq!(first.witness.bytes_verified, RAW.len() as u64);
        assert_eq!(first.witness.envelope_tail, tail);
        assert!(first.witness.envelope_tail_verified && first.witness.source_eof_verified);
        assert_eq!(first.witness.eos_granule, exact_proof.witness.eos_granule);

        native.bind_play_request(8, 0).unwrap();
        assert!(native.structural_evidence().is_none());
        assert!(!first.complete_for(8));
        let reset = native.terminal_diagnostic(8);
        assert_eq!(reset.envelope_profile_code, 2);
        assert!(!reset.envelope_tail_verified && !reset.source_eof_verified && !reset.complete_for_request);
        assert_eq!(drain(&mut native).unwrap(), expected);
        let rebound = native.structural_evidence().unwrap();
        assert!(rebound.complete_for(8) && !rebound.complete_for(7));
        assert!(rebound.proof_epoch > first.proof_epoch);
        native.seek(0).unwrap();
        assert!(native.structural_evidence().is_none());
        assert_eq!(native.terminal_diagnostic(8).envelope_profile_code, 2);
        assert_eq!(drain(&mut native).unwrap(), expected);
        let reseeked = native.structural_evidence().unwrap();
        assert!(reseeked.complete_for(8) && reseeked.proof_epoch > rebound.proof_epoch);
    }

    #[test]
    fn native_envelope_rejects_nonzero_or_oversized_suffix_and_exact_stays_exact() {
        let (bytes, _) = aligned_bytes();
        let mut exact = SymphoniaDecoder::new_strict(Cursor::new(bytes.clone())).unwrap();
        exact.bind_play_request(7, 0).unwrap();
        assert!(matches!(drain(&mut exact), Err(DecoderError::StrictOgg(StrictFailure::UnsupportedLayout))));
        assert!(exact.structural_evidence().is_none());
        let mut nonzero = bytes;
        *nonzero.last_mut().unwrap() = 1;
        let mut oversized = RAW.to_vec();
        oversized.extend_from_slice(&[0; 4]);
        for bytes in [nonzero, oversized] {
            let mut native = SymphoniaDecoder::new_native_spotify_stream(Cursor::new(bytes)).unwrap();
            native.bind_play_request(7, 0).unwrap();
            assert!(matches!(drain(&mut native), Err(DecoderError::StrictOgg(StrictFailure::UnsupportedLayout))));
            assert!(native.structural_evidence().is_none());
            assert!(!native.terminal_diagnostic(7).complete_for_request);
        }
    }
}
