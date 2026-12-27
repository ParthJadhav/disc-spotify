// Symphonia
// Copyright (c) 2019-2022 The Project Symphonia Developers.
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// Opt-in bounded, finite, single-Vorbis-stream structural validation prototype.

use super::*;
use crate::logical::AudioBoundary;
use std::convert::TryFrom;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum StrictFailure {
    InvalidLimits, InvalidGeneration, UnknownLength, UnsupportedCodec, UnsupportedLayout,
    Boundary, InvalidPage, Crc, MissingEos, TruncatedPage, Sequence, Continuation,
    Mapping, Granule, PacketBound, ResourceLimit, Io, Seek, Cancelled,
}

/// Exact remains the default. The native profile is an experimental compatibility rule,
/// not an authenticity certificate or a normative provider padding specification.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum StrictEnvelope { Exact, SpotifyZeroAlign4V1 }

fn spotify_zero_align4_tail(ogg_end: u64, source_length: u64) -> Option<u8> {
    let physical_end = 167u64.checked_add(ogg_end)?;
    let deficit = (4 - physical_end % 4) % 4;
    if deficit == 0 || ogg_end.checked_add(deficit)? != source_length { return None; }
    if physical_end.checked_add(deficit)? != 167u64.checked_add(source_length)? { return None; }
    u8::try_from(deficit).ok()
}

#[derive(Copy, Clone, Debug)]
pub struct StrictLimits {
    pub max_bytes: u64,
    pub max_pages: u64,
    pub max_packets: u64,
    pub max_packet_bytes: usize,
}
impl Default for StrictLimits {
    fn default() -> Self {
        Self { max_bytes: 32 * 1024 * 1024, max_pages: 8192,
            max_packets: 1_000_000, max_packet_bytes: 256 * 1024 }
    }
}
impl StrictLimits {
    fn valid(self) -> bool {
        self.max_bytes > 0 && self.max_bytes <= 32 * 1024 * 1024 &&
        self.max_pages > 0 && self.max_pages <= 8192 &&
        self.max_packets > 0 && self.max_packets <= 1_000_000 &&
        self.max_packet_bytes > 0 && self.max_packet_bytes <= 256 * 1024
    }
}

// Diagnostic only: declared count, read count, read status, content status, EOF status.
// Read status: 1=complete,2=premature EOF,3=IO; content: 0=unknown,1=zero,2=nonzero;
// EOF: 0=not probed,1=EOF,2=extra byte,3=IO. Disabled/out-of-budget performs no reads.
fn classify_declared_tail(enabled: bool, count: u64,
    mut read_byte: impl FnMut() -> std::io::Result<u8>) -> Option<(u8, u8, u8, u8, u8)> {
    if !enabled || !(1..=15).contains(&count) { return None; }
    let declared = u8::try_from(count).ok()?;
    let mut read = 0u8;
    let mut nonzero = false;
    for _ in 0..declared {
        match read_byte() {
            Ok(byte) => { read += 1; nonzero |= byte != 0; },
            Err(error) => {
                let code = if error.kind() == std::io::ErrorKind::UnexpectedEof {2} else {3};
                return Some((declared, read, code, 0, 0));
            }
        }
    }
    let eof = match read_byte() {
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => 1,
        Ok(_) => 2,
        Err(_) => 3,
    };
    Some((declared, read, 1, if nonzero {2} else {1}, eof))
}

/// A generation-bound structural witness, not a codec-integrity or authenticity certificate.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct StrictWitness {
    pub envelope_profile: StrictEnvelope,
    pub source_span_length: u64,
    pub envelope_tail: u8,
    pub envelope_tail_verified: bool,
    pub source_eof_verified: bool,
    pub generation: u64,
    pub bytes_verified: u64,
    pub pages_verified: u64,
    pub packets_returned: u64,
    pub selected_serial: u32,
    pub eos_granule: Option<u64>,
    pub eos_observed: bool,
    pub packet_queue_drained: bool,
    pub prefix_verified: bool,
    pub structurally_complete: bool,
    pub decoder_integrity_verified: bool,
    pub failure: Option<StrictFailure>,
}

impl StrictWitness {
    /// The whole declared source span is accounted for. EOF is the source's EOF
    /// (the CDN-declared object for streaming), not an HTTP-server overrun proof.
    pub fn source_span_complete(&self) -> bool {
        if self.failure.is_some() || !self.eos_observed || self.bytes_verified == 0 ||
            self.source_span_length == 0 || !self.envelope_tail_verified || !self.source_eof_verified {
            return false;
        }
        if self.envelope_tail == 0 { return self.bytes_verified == self.source_span_length; }
        match self.envelope_profile {
            StrictEnvelope::Exact => false,
            StrictEnvelope::SpotifyZeroAlign4V1 =>
                spotify_zero_align4_tail(self.bytes_verified, self.source_span_length) == Some(self.envelope_tail),
        }
    }
}

#[derive(Clone, Copy)]
struct SeekBudget {
    started: std::time::Instant,
}
impl SeekBudget {
    fn new() -> Self {Self {started:std::time::Instant::now()}}
    fn exhausted(self)->bool {
        // The finite source retains StrictLimits, including on a resumed page.
        // Bound stalled acquisition separately (including source waits).
        self.started.elapsed()>=std::time::Duration::from_secs(60)
    }
}

const MAX_CHECKPOINTS: usize = 128;

#[derive(Clone, Copy)]
struct Checkpoint {
    offset: u64,
    pages: u64,
    packets: u64,
    through: u64,
    boundary: AudioBoundary,
}

/// Strict pages and the actual upstream Vorbis mapper/packet queue. The tolerant reader APIs are
/// untouched. Only finite single-serial Vorbis streams beginning at byte zero are supported.
/// A complete witness requires legal Ogg EOS, every packet returned, and positive full-source
/// span/EOF proof under its explicit profile. Exact requires Ogg EOS at the declared source end.
/// Reads may block in the source; cancel() is cooperative between calls, not an I/O interrupt.
pub struct StrictOggReader {
    checkpoints: Vec<Checkpoint>,
    seek_budget: Option<SeekBudget>,
    inner: Option<OggReader>,
    limits: StrictLimits,
    length: u64,
    next_sequence: u32,
    witness: StrictWitness,
    pending_packet: Option<Packet>,
    packets_acquired: u64,
    acquired_through: u64,
    // Unqualified refusal data: site, BOS, EOS, serial-match, logical end, declared length.
    // Kept separate from StrictWitness and every completion/admission predicate.
    layout_diagnostic: Option<(u8, bool, bool, bool, u64, u64)>,
    tail_diagnostic: Option<(u8, u8, u8, u8, u8)>,
}
impl StrictOggReader {
    pub fn try_new(source: MediaSourceStream, options: &FormatOptions,
        generation: u64, limits: StrictLimits) -> std::result::Result<Self, StrictFailure> {
        Self::try_new_profile(source, options, generation, limits, StrictEnvelope::Exact)
    }
    /// The private streaming spool publishes immutable ranges. This profile
    /// can reuse page boundaries already verified on this same reader.
    pub fn try_new_spotify_zero_align4_v1(source: MediaSourceStream, options: &FormatOptions,
        generation: u64, limits: StrictLimits) -> std::result::Result<Self, StrictFailure> {
        Self::try_new_profile(source, options, generation, limits, StrictEnvelope::SpotifyZeroAlign4V1)
    }
    fn try_new_profile(source: MediaSourceStream, options: &FormatOptions,
        generation: u64, limits: StrictLimits, profile: StrictEnvelope) -> std::result::Result<Self, StrictFailure> {
        Self::try_new_budget(source, options, generation, limits, profile, None)
    }
    fn try_new_budget(mut source: MediaSourceStream, options:&FormatOptions, generation:u64,
        limits:StrictLimits, profile:StrictEnvelope, seek_budget:Option<SeekBudget>)
        -> std::result::Result<Self,StrictFailure> {
        if !limits.valid() { return Err(StrictFailure::InvalidLimits); }
        if generation == 0 { return Err(StrictFailure::InvalidGeneration); }
        if source.pos() != 0 { return Err(StrictFailure::Boundary); }
        let length = source.byte_len().filter(|n| *n > 0).ok_or(StrictFailure::UnknownLength)?;
        if length > limits.max_bytes { return Err(StrictFailure::ResourceLimit); }
        source.ensure_seekback_buffer(OGG_PAGE_MAX_SIZE);
        let pages = PageReader::try_new_strict(&mut source)
            .map_err(|e| Self::page_error(e, false))?;
        let first = pages.page();
        if !first.header.is_first_page || first.header.is_last_page ||
            first.header.is_continuation || first.header.sequence != 0 ||
            first.num_packets() != 1 || first.packets().partial_packet().is_some() {
            return Err(StrictFailure::UnsupportedLayout);
        }
        if first.header.absgp != 0 { return Err(StrictFailure::Granule); }
        let ident = first.packets().next().ok_or(StrictFailure::Mapping)?;
        if ident.len() > limits.max_packet_bytes { return Err(StrictFailure::PacketBound); }
        let mapper = mappings::detect(ident).map_err(|_| StrictFailure::Mapping)?
            .ok_or(StrictFailure::UnsupportedCodec)?;
        if mapper.name() != "vorbis" { return Err(StrictFailure::UnsupportedCodec); }
        let serial = first.header.serial;
        let mut streams = BTreeMap::new();
        streams.insert(serial, LogicalStream::new(mapper, options.enable_gapless));
        let position = source.pos();
        if position >= length { return Err(StrictFailure::MissingEos); }
        let inner = OggReader { reader: source, pages, options: *options,
            streams, tracks: Vec::new(), cues: Vec::new(), metadata: Default::default(),
            phys_byte_range_start: 0, phys_byte_range_end: Some(length) };
        let mut reader = Self { checkpoints: Vec::new(), seek_budget, inner: Some(inner), limits, length, next_sequence: 1,
            witness: StrictWitness { envelope_profile: profile, source_span_length: length,
                envelope_tail: 0, envelope_tail_verified: false, source_eof_verified: false,
                generation, bytes_verified: position, pages_verified: 1,
                packets_returned: 0, selected_serial: serial, eos_granule: None,
                eos_observed: false, packet_queue_drained: false, prefix_verified: true,
                structurally_complete: false, decoder_integrity_verified: false, failure: None },
            pending_packet: None, packets_acquired: 0, acquired_through: 0,
            layout_diagnostic: None, tail_diagnostic: None };
        // Acquire headers without the tolerant physical probing/resynchronization path.
        while !reader.inner.as_ref().unwrap().streams[&serial].is_ready() {
            if let Err(e) = reader.read_page() { return Err(reader.latch(e)); }
        }
        reader.refresh_track();
        Ok(reader)
    }

    fn page_error(error: Error, at_end: bool) -> StrictFailure {
        match error {
            Error::IoError(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                if at_end { StrictFailure::MissingEos } else { StrictFailure::TruncatedPage }
            }
            Error::IoError(_) => StrictFailure::Io,
            Error::DecodeError("ogg: crc mismatch") => StrictFailure::Crc,
            Error::DecodeError("ogg: strict page boundary missing marker") => StrictFailure::Boundary,
            _ => StrictFailure::InvalidPage,
        }
    }
    fn mapping_error(error: Error) -> StrictFailure {
        match error {
            Error::DecodeError("ogg: strict packet bound") => StrictFailure::PacketBound,
            Error::DecodeError("ogg: strict packet continuation") => StrictFailure::Continuation,
            Error::DecodeError("ogg: strict page sequence") => StrictFailure::Sequence,
            Error::DecodeError("ogg: strict invalid granule") => StrictFailure::Granule,
            _ => StrictFailure::Mapping,
        }
    }
    fn latch(&mut self, failure: StrictFailure) -> StrictFailure {
        self.witness.failure = Some(failure);
        self.witness.structurally_complete = false;
        self.witness.packet_queue_drained = false;
        self.witness.envelope_tail = 0;
        self.witness.envelope_tail_verified = false;
        self.witness.source_eof_verified = false;
        failure
    }
    fn refresh_track(&mut self) {
        let inner = self.inner.as_mut().unwrap();
        let serial = self.witness.selected_serial;
        inner.tracks = vec![Track::new(serial, inner.streams[&serial].codec_params().clone())];
    }
    fn read_page(&mut self) -> std::result::Result<(), StrictFailure> {
        if self.seek_budget.is_some_and(|b|b.exhausted()) {
            return Err(StrictFailure::ResourceLimit);
        }
        if self.witness.pages_verified >= self.limits.max_pages {
            return Err(StrictFailure::ResourceLimit);
        }
        let length = self.length;
        let inner = self.inner.as_mut().unwrap();
        let before = inner.reader.pos();
        if before >= length { return Err(StrictFailure::MissingEos); }
        inner.pages.try_next_page_strict(&mut inner.reader)
            .map_err(|e| Self::page_error(e, before == length))?;
        let after = inner.reader.pos();
        if after <= before || after > self.length || after > self.limits.max_bytes {
            return Err(StrictFailure::TruncatedPage);
        }
        let page = inner.pages.page();
        let header = page.header;
        if header.serial != self.witness.selected_serial || header.is_first_page {
            self.layout_diagnostic = Some((1, header.is_first_page, header.is_last_page,
                header.serial == self.witness.selected_serial, after, length));
            return Err(StrictFailure::UnsupportedLayout);
        }
        if header.sequence != self.next_sequence { return Err(StrictFailure::Sequence); }
        let stream = inner.streams.get_mut(&header.serial).unwrap();
        let was_ready = stream.is_ready();
        let side_data = stream.read_page_strict(&page, self.limits.max_packet_bytes)
            .map_err(Self::mapping_error)?;
        if !was_ready && stream.has_packets() {
            self.layout_diagnostic = Some((2, header.is_first_page, header.is_last_page,
                header.serial == self.witness.selected_serial, after, length));
            return Err(StrictFailure::UnsupportedLayout);
        }
        for data in side_data {
            if let SideData::Metadata(revision) = data { inner.metadata.push(revision); }
        }
        if header.is_last_page {
            if !stream.is_ready() || stream.strict_partial_packet_len() != 0 ||
                header.absgp == u64::MAX { return Err(StrictFailure::Continuation); }
            let mut verified_tail = 0;
            if after != length {
                let native_tail = if self.witness.envelope_profile == StrictEnvelope::SpotifyZeroAlign4V1 {
                    spotify_zero_align4_tail(after, length)
                } else { None };
                if let Some(tail) = native_tail {
                    // Verify the full original declared suffix and source EOF without hiding
                    // bytes or changing the Ogg extent/counters. No environment grants admission.
                    let observed = classify_declared_tail(true, u64::from(tail), || inner.reader.read_byte());
                    if observed != Some((tail, tail, 1, 1, 1)) {
                        self.layout_diagnostic = Some((3, header.is_first_page, header.is_last_page,
                            header.serial == self.witness.selected_serial, after, length));
                        if std::env::var_os("DISC_TERMINAL_DIAGNOSTIC").as_deref() == Some(std::ffi::OsStr::new("1")) {
                            self.tail_diagnostic = observed;
                        }
                        if observed.is_some_and(|(_, _, read, _, eof)| read == 3 || eof == 3) {
                            return Err(StrictFailure::Io);
                        }
                        return Err(StrictFailure::UnsupportedLayout);
                    }
                    verified_tail = tail;
                } else {
                    self.layout_diagnostic = Some((3, header.is_first_page, header.is_last_page,
                        header.serial == self.witness.selected_serial, after, length));
                    if let Some(remaining) = length.checked_sub(after) {
                        let enabled = std::env::var_os("DISC_TERMINAL_DIAGNOSTIC").as_deref() == Some(std::ffi::OsStr::new("1"));
                        self.tail_diagnostic = classify_declared_tail(enabled, remaining, || inner.reader.read_byte());
                    }
                    return Err(StrictFailure::UnsupportedLayout);
                }
            } else {
                // byte_len is advisory. Require actual source EOF, including any buffered
                // byte beyond the declared length; never certify a hidden trailing/chained layout.
                match inner.reader.read_byte() {
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => (),
                    Ok(_) => {
                        self.layout_diagnostic = Some((4, header.is_first_page, header.is_last_page,
                            header.serial == self.witness.selected_serial, after, length));
                        return Err(StrictFailure::UnsupportedLayout);
                    }
                    Err(_) => return Err(StrictFailure::Io),
                }
            }
            self.witness.envelope_tail = verified_tail;
            self.witness.envelope_tail_verified = true;
            self.witness.source_eof_verified = true;
            self.witness.eos_observed = true;
            self.witness.eos_granule = Some(header.absgp);
        }
        self.witness.pages_verified += 1;
        self.witness.bytes_verified = after;
        self.next_sequence = header.sequence.wrapping_add(1);
        self.refresh_track();
        Ok(())
    }
    pub fn next_packet(&mut self) -> std::result::Result<Option<Packet>, StrictFailure> {
        let result = self.acquire_packet();
        if matches!(result, Ok(Some(_))) { self.witness.packets_returned += 1; }
        result
    }
    fn acquire_packet(&mut self) -> std::result::Result<Option<Packet>, StrictFailure> {
        if let Some(failure) = self.witness.failure { return Err(failure); }
        if let Some(packet) = self.pending_packet.take() { return Ok(Some(packet)); }
        loop {
            if self.seek_budget.is_some_and(|b|b.exhausted()) {
                return Err(self.latch(StrictFailure::ResourceLimit));
            }
            let inner = self.inner.as_mut().unwrap();
            if let Some(packet) = inner.streams.get_mut(&self.witness.selected_serial).unwrap().next_packet() {
                if self.packets_acquired >= self.limits.max_packets {
                    return Err(self.latch(StrictFailure::ResourceLimit));
                }
                self.packets_acquired += 1;
                self.acquired_through = self.acquired_through.max(packet.ts.saturating_add(packet.dur));
                return Ok(Some(packet));
            }
            if self.witness.eos_observed {
                self.witness.packet_queue_drained = true;
                self.witness.structurally_complete = self.witness.prefix_verified && self.witness.source_span_complete();
                return Ok(None);
            }
            self.remember_boundary();
            if let Err(failure) = self.read_page() { return Err(self.latch(failure)); }
        }
    }

    fn remember_boundary(&mut self) {
        if self.witness.envelope_profile != StrictEnvelope::SpotifyZeroAlign4V1 ||
            self.checkpoints.len() >= MAX_CHECKPOINTS { return; }
        // One ascending index per reader. Revisiting a page cannot grow it.
        let offset = self.witness.bytes_verified;
        let previous = self.checkpoints.last().map_or(0, |point| point.offset);
        if offset < previous + self.length.div_ceil(MAX_CHECKPOINTS as u64) { return; }
        let inner = self.inner.as_mut().unwrap();
        let stream = inner.streams.get_mut(&self.witness.selected_serial).unwrap();
        if let Some(boundary) = stream.audio_boundary() {
            self.checkpoints.push(Checkpoint {
                offset, boundary, pages: self.witness.pages_verified,
                packets: self.packets_acquired, through: self.acquired_through,
            });
        }
    }

    fn reuse_prefix(&mut self, target: u64) -> std::result::Result<bool, StrictFailure> {
        if self.witness.envelope_profile != StrictEnvelope::SpotifyZeroAlign4V1 ||
            self.witness.failure.is_some() || self.witness.eos_observed { return Ok(false); }

        // Replay stops at the first packet whose end is >= target. Equality
        // must therefore choose an earlier boundary, even for a queued packet.
        let forward = target > self.acquired_through;
        let point = match self.checkpoints.iter().rev().find(|p| p.through < target) {
            Some(p) if !forward || p.through > self.acquired_through => *p,
            _ => return Ok(forward),
        };
        let inner = self.inner.as_mut().unwrap();
        if inner.reader.seek(SeekFrom::Start(point.offset)).ok() != Some(point.offset) ||
            inner.streams.get_mut(&self.witness.selected_serial).unwrap()
                .restore_boundary(point.boundary).is_none() {
            return Err(self.latch(StrictFailure::Seek));
        }
        self.pending_packet = None;
        self.packets_acquired = point.packets;
        self.acquired_through = point.through;
        self.witness.bytes_verified = point.offset;
        self.witness.pages_verified = point.pages;
        // Single serial, BOS sequence 0, no gaps and at most 8192 pages.
        self.next_sequence = point.pages as u32;
        Ok(true)
    }
    pub fn tracks(&self) -> &[Track] {
        self.inner.as_ref().map_or(&[], |inner| inner.tracks.as_slice())
    }
    pub fn metadata(&mut self) -> Option<Metadata<'_>> {
        self.inner.as_mut().map(|inner| inner.metadata.metadata())
    }
    pub fn witness(&self) -> StrictWitness { self.witness }
    pub fn layout_diagnostic(&self) -> Option<(u8, bool, bool, bool, u64, u64)> {
        if self.witness.failure == Some(StrictFailure::UnsupportedLayout) { self.layout_diagnostic } else { None }
    }
    pub fn tail_diagnostic(&self) -> Option<(u8, u8, u8, u8, u8)> {
        if self.witness.failure == Some(StrictFailure::UnsupportedLayout) { self.tail_diagnostic } else { None }
    }
    pub fn cancel(&mut self) { self.latch(StrictFailure::Cancelled); }

    /// Nonzero seeks invalidate continuous-prefix certification even when
    /// every skipped page is verified. Zero always starts over at BOS.
    pub fn seek(&mut self, _mode: SeekMode, to: SeekTo, generation: u64)
        -> std::result::Result<SeekedTo, StrictFailure> {
        self.seek_with_budget(to,generation,SeekBudget::new())
    }
    fn seek_with_budget(&mut self,to:SeekTo,generation:u64,budget:SeekBudget)
        -> std::result::Result<SeekedTo,StrictFailure> {
        self.layout_diagnostic = None; // A new attempt never projects a preceding layout refusal.
        self.tail_diagnostic = None;
        self.witness.envelope_tail = 0;
        self.witness.envelope_tail_verified = false;
        self.witness.source_eof_verified = false;
        if generation <= self.witness.generation { return Err(StrictFailure::InvalidGeneration); }
        if self.inner.is_none() { return Err(self.witness.failure.unwrap_or(StrictFailure::Seek)); }
        let serial = self.witness.selected_serial;
        let params = &self.tracks()[0].codec_params;
        let required_ts = match to {
            SeekTo::TimeStamp { ts, track_id } if track_id == serial => ts,
            SeekTo::Time { time, track_id } if track_id.map_or(true, |id| id == serial) => {
                let rate = params.sample_rate.ok_or(StrictFailure::Seek)?;
                TimeBase::new(1, rate).calc_timestamp(time)
            }
            _ => return Err(StrictFailure::Seek),
        };
        if required_ts < params.start_ts { return Err(StrictFailure::Seek); }
        if self.reuse_prefix(required_ts)? {
            self.witness.generation = generation;
            self.witness.packets_returned = 0;
            self.seek_budget = Some(budget);
        } else {
            let mut inner = self.inner.take().unwrap();
            if inner.reader.seek(SeekFrom::Start(0)).is_err() {
                self.inner = Some(inner);
                return Err(self.latch(StrictFailure::Seek));
            }
            let fresh = Self::try_new_budget(inner.reader, &inner.options, generation,
                self.limits, self.witness.envelope_profile, Some(budget));
            match fresh {
                Ok(reader) => *self = reader,
                Err(failure) => { self.witness.generation = generation; return Err(self.latch(failure)); }
            }
        }
        if self.witness.selected_serial != serial { return Err(self.latch(StrictFailure::Seek)); }
        if required_ts != 0 { self.witness.prefix_verified = false; }
        loop {
            match self.acquire_packet()? {
                Some(packet) if packet.ts.saturating_add(packet.dur) >= required_ts => {
                    let actual_ts = packet.ts;
                    self.pending_packet = Some(packet);
                    self.seek_budget = None;
                    return Ok(SeekedTo { track_id: serial, required_ts, actual_ts });
                }
                Some(_) => (),
                None => return Err(self.latch(StrictFailure::Seek)),
            }
        }
    }
}

#[cfg(test)]
mod tail_diagnostic_tests {
    use super::classify_declared_tail;
    use std::io::{Error, ErrorKind};

    #[test]
    fn complete_three_byte_zero_and_nonzero_tails() {
        for (bytes, content) in [([0, 0, 0], 1), ([0, 7, 0], 2)] {
            let mut source = bytes.iter().copied();
            let mut calls = 0;
            let observed = classify_declared_tail(true, 3, || {
                calls += 1;
                source.next().ok_or_else(|| Error::from(ErrorKind::UnexpectedEof))
            });
            assert_eq!(observed, Some((3, 3, 1, content, 1)));
            assert_eq!(calls, 4);
        }
    }

    #[test]
    fn premature_eof_and_io_keep_partial_content_unknown() {
        for (kind, code) in [(ErrorKind::UnexpectedEof, 2), (ErrorKind::Other, 3)] {
            let mut calls = 0;
            let observed = classify_declared_tail(true, 3, || {
                calls += 1;
                if calls == 1 {Ok(7)} else {Err(Error::from(kind))}
            });
            assert_eq!(observed, Some((3, 1, code, 0, 0)));
            assert_eq!(calls, 2);
        }
    }

    #[test]
    fn physical_extra_byte_and_io_do_not_establish_eof() {
        for extra in [true, false] {
            let mut calls = 0;
            let observed = classify_declared_tail(true, 3, || {
                calls += 1;
                if calls <= 3 {Ok(0)} else if extra {Ok(7)} else {Err(Error::from(ErrorKind::Other))}
            });
            assert_eq!(observed, Some((3, 3, 1, 1, if extra {2} else {3})));
            assert_eq!(calls, 4);
        }
    }

    #[test]
    fn one_and_fifteen_byte_budgets_use_only_one_eof_probe() {
        for declared in [1u64, 15] {
            let mut calls = 0;
            let observed = classify_declared_tail(true, declared, || {
                calls += 1;
                if calls <= declared {Ok(0)} else {Err(Error::from(ErrorKind::UnexpectedEof))}
            });
            assert_eq!(observed, Some((declared as u8, declared as u8, 1, 1, 1)));
            assert_eq!(calls, declared + 1);
        }
    }

    #[test]
    fn disabled_zero_and_oversized_budgets_never_read() {
        for (enabled, declared) in [(false, 3), (true, 0), (true, 16), (true, u64::MAX)] {
            let mut calls = 0;
            assert_eq!(classify_declared_tail(enabled, declared, || {calls += 1; Ok(0)}), None);
            assert_eq!(calls, 0);
        }
    }
}

#[cfg(test)]
mod native_envelope_tests {
    use super::*;
    use std::io::{self, Cursor, Read, Seek};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use symphonia_core::io::MediaSource;

    const RAW: &[u8] = include_bytes!("../../fixtures/highpacket.ogg");

    struct Source {
        cursor: Cursor<Vec<u8>>,
        declared: u64,
        fail_at: Option<u64>,
        read: Arc<AtomicUsize>,
    }
    impl Read for Source {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if buffer.is_empty() { return Ok(0); }
            let size = if let Some(boundary) = self.fail_at {
                let position = self.cursor.position();
                if position >= boundary { return Err(io::ErrorKind::Other.into()); }
                buffer.len().min(usize::try_from(boundary - position).unwrap_or(usize::MAX))
            } else { buffer.len() };
            let n = self.cursor.read(&mut buffer[..size])?;
            self.read.fetch_add(n, Ordering::Relaxed);
            Ok(n)
        }
    }
    impl Seek for Source {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> { self.cursor.seek(position) }
    }
    impl MediaSource for Source {
        fn is_seekable(&self) -> bool { true }
        fn byte_len(&self) -> Option<u64> { Some(self.declared) }
    }
    fn make(bytes: Vec<u8>, declared: u64, fail_at: Option<u64>, profile: StrictEnvelope) -> StrictOggReader {
        counted(bytes, declared, fail_at, profile).0
    }
    fn counted(bytes: Vec<u8>, declared: u64, fail_at: Option<u64>, profile: StrictEnvelope)
        -> (StrictOggReader, Arc<AtomicUsize>) {
        let read = Arc::new(AtomicUsize::new(0));
        let source = MediaSourceStream::new(Box::new(Source {cursor: Cursor::new(bytes),
            declared, fail_at, read: read.clone()}), Default::default());
        let options = FormatOptions {enable_gapless: true, ..Default::default()};
        let reader = match profile {
            StrictEnvelope::Exact => StrictOggReader::try_new(source, &options, 1, Default::default()),
            StrictEnvelope::SpotifyZeroAlign4V1 => StrictOggReader::try_new_spotify_zero_align4_v1(source, &options, 1, Default::default()),
        }.unwrap();
        (reader, read)
    }
    fn drain(reader: &mut StrictOggReader) -> std::result::Result<u64, StrictFailure> {
        let mut packets = 0;
        while reader.next_packet()?.is_some() { packets += 1; }
        Ok(packets)
    }
    fn padded(tail: &[u8]) -> Vec<u8> {
        let mut bytes = RAW.to_vec(); bytes.extend_from_slice(tail); bytes
    }
    fn refused(bytes: Vec<u8>, declared: u64, fail_at: Option<u64>, profile: StrictEnvelope, failure: StrictFailure) {
        let mut reader = make(bytes, declared, fail_at, profile);
        assert_eq!(drain(&mut reader), Err(failure));
        let witness = reader.witness();
        assert_eq!(witness.failure, Some(failure));
        assert!(!witness.eos_observed && !witness.structurally_complete && !witness.source_span_complete());
        assert!(!witness.envelope_tail_verified && !witness.source_eof_verified);
        assert_eq!(witness.envelope_tail, 0);
        assert!(matches!(reader.next_packet(),Err(error) if error==failure));
    }

    mod long_seek { use symphonia_core as core; include!("../../fixtures/long_seek.rs"); }
    use long_seek::long_track;

    #[test]
    fn native_forward_seeks_read_the_stream_once_and_recheck_the_tail() {
        let (bytes, end) = long_track(include_bytes!("../../fixtures/seek-320k.ogg"), 60);
        let len = bytes.len();
        let (mut reader, read) = counted(bytes.clone(), len as u64, None, StrictEnvelope::SpotifyZeroAlign4V1);
        let mut replay = make(bytes, len as u64, None, StrictEnvelope::Exact);
        let track_id = reader.witness.selected_serial;
        for epoch in 2..=4 {
            let target = || SeekTo::TimeStamp { ts: end * (epoch + 4) / 10, track_id };
            let seek = reader.seek(SeekMode::Accurate, target(), epoch).unwrap();
            let expected = replay.seek(SeekMode::Accurate, target(), epoch).unwrap();
            assert_eq!(seek.actual_ts, expected.actual_ts);
            assert_eq!(reader.witness.generation, epoch);
            assert_eq!(reader.witness.packets_returned, 0);
            assert!(!reader.witness.prefix_verified && !reader.witness.source_span_complete());
            assert_eq!(reader.packets_acquired, replay.packets_acquired);
            assert_eq!(reader.witness.pages_verified, replay.witness.pages_verified);
            if epoch != 3 { // Also seek across a packet still queued by the previous seek.
                let packet = reader.next_packet().unwrap().unwrap();
                assert_eq!(packet.data, replay.next_packet().unwrap().unwrap().data);
            }
        }
        assert_eq!(drain(&mut reader), drain(&mut replay));
        assert!(reader.witness.source_span_complete() && reader.witness.packet_queue_drained);
        assert!(!reader.witness.structurally_complete && !reader.witness.prefix_verified);
        assert_eq!(read.load(Ordering::Relaxed), len);
    }

    #[test]
    fn forward_seek_observes_budget_packet_limits_and_unread_corruption() {
        let (bytes, end) = long_track(include_bytes!("../../fixtures/seek-160k.ogg"), 30);
        let len = bytes.len();
        let profile = StrictEnvelope::SpotifyZeroAlign4V1;
        let mut reader = make(bytes.clone(), len as u64, None, profile);
        let track_id = reader.witness.selected_serial;
        let target = |ts| SeekTo::TimeStamp { ts, track_id };
        let seek = |reader: &mut StrictOggReader, epoch| reader.seek(SeekMode::Accurate, target(end/3), epoch).unwrap();
        seek(&mut reader, 2);
        reader.limits.max_packets = reader.packets_acquired + 1;
        assert_eq!(reader.seek(SeekMode::Accurate, target(end/2), 3).unwrap_err(), StrictFailure::ResourceLimit);
        assert!(!reader.witness.source_span_complete());

        let mut reader = make(bytes.clone(), len as u64, None, profile);
        seek(&mut reader, 2);
        let expired = SeekBudget { started: std::time::Instant::now() - std::time::Duration::from_secs(61) };
        assert_eq!(reader.seek_with_budget(target(end/2), 3, expired).unwrap_err(), StrictFailure::ResourceLimit);
        assert!(!reader.witness.source_span_complete());

        let mut corrupt = bytes;
        corrupt[len - 1] ^= 1;
        let mut reader = make(corrupt, len as u64, None, profile);
        seek(&mut reader, 2);
        assert_eq!(reader.seek(SeekMode::Accurate, target(end), 3).unwrap_err(), StrictFailure::Crc);
        assert!(matches!(reader.next_packet(), Err(StrictFailure::Crc)));
        assert!(!reader.witness.source_span_complete());
    }

    #[test]
    fn native_boundary_and_reverse_reuse_validated_pages_until_eos() {
        let (bytes, end) = long_track(include_bytes!("../../fixtures/seek-320k.ogg"), 30);
        let len = bytes.len();
        let (mut reader, read) = counted(bytes, len as u64, None, StrictEnvelope::SpotifyZeroAlign4V1);
        let track_id = reader.witness.selected_serial;
        let seek = |reader: &mut StrictOggReader, ts, epoch| {
            reader.seek(SeekMode::Accurate, SeekTo::TimeStamp {ts, track_id}, epoch).unwrap()
        };
        seek(&mut reader, end/2, 2);
        let packet = reader.next_packet().unwrap().unwrap();
        let before = read.load(Ordering::Relaxed);
        assert_eq!(seek(&mut reader, packet.ts + packet.dur, 3).actual_ts, packet.ts);
        assert!(read.load(Ordering::Relaxed) - before < len/8);
        let before = read.load(Ordering::Relaxed);
        seek(&mut reader, end/4, 4);
        assert!(read.load(Ordering::Relaxed) - before < len/8);
        drain(&mut reader).unwrap();
        let before = read.load(Ordering::Relaxed);
        seek(&mut reader, end*9/10, 5);
        assert!(read.load(Ordering::Relaxed) > before + len/2);
        assert!(!reader.witness.eos_observed && !reader.witness.source_span_complete());
    }

    #[test]
    fn native_repeated_reverse_seeks_match_replay_and_bound_io() {
        for seed in [include_bytes!("../../fixtures/seek-160k.ogg").as_slice(),
            include_bytes!("../../fixtures/seek-320k.ogg").as_slice()] {
            let (bytes, end) = long_track(seed, 60);
            let len = bytes.len();
            let (mut reader, read) = counted(bytes.clone(), len as u64, None, StrictEnvelope::SpotifyZeroAlign4V1);
            let mut replay = make(bytes, len as u64, None, StrictEnvelope::Exact);
            let track_id = reader.witness.selected_serial;
            for (index, percent) in [93, 81, 76, 90, 90, 14, 19, 61, 60, 92].iter().enumerate() {
                let before = read.load(Ordering::Relaxed);
                let epoch = index as u64 + 2;
                let target = || SeekTo::TimeStamp { ts: end * percent / 100, track_id };
                let seek = reader.seek(SeekMode::Accurate, target(), epoch).unwrap();
                let expected = replay.seek(SeekMode::Accurate, target(), epoch).unwrap();
                assert_eq!(seek.actual_ts, expected.actual_ts);
                assert_eq!(reader.witness.generation, epoch);
                assert_eq!(reader.witness.packets_returned, 0);
                assert!(!reader.witness.prefix_verified && !reader.witness.source_span_complete());
                assert_eq!(reader.packets_acquired, replay.packets_acquired);
                assert_eq!(reader.witness.pages_verified, replay.witness.pages_verified);
                assert_eq!(reader.witness.bytes_verified, replay.witness.bytes_verified);
                if index != 0 {
                    let delta = read.load(Ordering::Relaxed) - before;
                    assert!(delta < len/8, "target {} read {} of {} bytes", percent, delta, len);
                }
                // Seek across both queued and consumed target packets.
                if index % 2 == 0 {
                    for _ in 0..4 {
                        let a = reader.next_packet().unwrap().unwrap();
                        let b = replay.next_packet().unwrap().unwrap();
                        assert_eq!((a.ts, a.dur, a.data), (b.ts, b.dur, b.data));
                    }
                }
            }
            assert_eq!(drain(&mut reader), drain(&mut replay));
            assert!(reader.witness.source_span_complete() && !reader.witness.structurally_complete);
        }
    }

    #[test]
    fn checkpoint_boundary_is_exclusive_and_zero_starts_over() {
        let (bytes, end) = long_track(include_bytes!("../../fixtures/seek-320k.ogg"), 60);
        let len = bytes.len() as u64;
        let mut reader = make(bytes.clone(), len, None, StrictEnvelope::SpotifyZeroAlign4V1);
        let mut exact = make(bytes, len, None, StrictEnvelope::Exact);
        let track_id = reader.witness.selected_serial;
        let target = |ts| SeekTo::TimeStamp { ts, track_id };
        for r in [&mut reader, &mut exact] {
            r.seek(SeekMode::Accurate, target(end * 9 / 10), 2).unwrap();
        }
        assert!(exact.checkpoints.is_empty());
        let count = reader.checkpoints.len();
        assert!(count > 2 && count <= MAX_CHECKPOINTS);
        assert!(reader.checkpoints.capacity() * std::mem::size_of::<Checkpoint>() <= 8192);
        let boundary = reader.checkpoints[count / 2].through;
        for (i, &ts) in [boundary, boundary + 1, boundary - 1].iter().enumerate() {
            for r in [&mut reader, &mut exact] {
                r.seek(SeekMode::Accurate, target(ts), 3 + i as u64).unwrap();
            }
            let a = reader.next_packet().unwrap().unwrap();
            let b = exact.next_packet().unwrap().unwrap();
            assert_eq!((a.ts, a.dur, a.data), (b.ts, b.dur, b.data));
            assert_eq!(reader.checkpoints.len(), count);
        }
        reader.seek(SeekMode::Accurate, target(0), 6).unwrap();
        assert!(reader.checkpoints.is_empty() && reader.witness.prefix_verified);
        drain(&mut reader).unwrap();
        assert!(reader.witness.structurally_complete && reader.witness.source_span_complete());
    }

    #[test]
    fn checkpoint_skips_split_packets_and_resumes_before_another_split() {
        // Audio pages 2 and 4 of this fixture end inside packets.
        let mut r = make(RAW.to_vec(), RAW.len() as u64, None, StrictEnvelope::SpotifyZeroAlign4V1);
        let mut replay = make(RAW.to_vec(), RAW.len() as u64, None, StrictEnvelope::Exact);
        let track_id = r.witness.selected_serial;
        let target = |ts| SeekTo::TimeStamp { ts, track_id };
        r.seek(SeekMode::Accurate, target(110000), 2).unwrap();
        assert_eq!(r.checkpoints.iter().map(|p| p.pages).collect::<Vec<_>>(), [4]);
        r.seek(SeekMode::Accurate, target(90000), 3).unwrap();
        replay.seek(SeekMode::Accurate, target(90000), 3).unwrap();
        while let Some(a) = r.next_packet().unwrap() {
            let b = replay.next_packet().unwrap().unwrap();
            assert_eq!((a.ts, a.dur, a.data), (b.ts, b.dur, b.data));
        }
        assert!(replay.next_packet().unwrap().is_none());
        assert!(r.witness.source_span_complete() && !r.witness.structurally_complete);
    }

    #[test]
    fn checkpoint_restores_the_previous_short_vorbis_block() {
        use symphonia_core::{checksum::Crc32, io::Monitor};
        fn seal(page: &mut [u8]) {
            page[22..26].fill(0);
            let mut crc = Crc32::new(0);
            crc.process_buf_bytes(page);
            page[22..26].copy_from_slice(&crc.crc().to_le_bytes());
        }
        // Retain just the two header pages. These one-byte mode markers
        // exercise demux timing only, not the decoder.
        let mut bytes = include_bytes!("../../fixtures/seek-160k.ogg")[..3407].to_vec();
        bytes[56] = 0xb8; // Block sizes 256 and 2048.
        seal(&mut bytes[..58]);
        let granules = [0u64, 1024, 1600, 2176, 3200, 4224];
        for (i, gp) in granules.iter().enumerate() {
            let mut page = bytes[..29].to_vec();
            page[5] = if i + 1 == granules.len() { 4 } else { 0 };
            page[6..14].copy_from_slice(&gp.to_le_bytes());
            page[18..22].copy_from_slice(&(i as u32 + 2).to_le_bytes());
            page[27] = 1;
            page[28] = if i == 2 { 0 } else { 14 };
            seal(&mut page);
            bytes.extend(page);
        }
        let len = bytes.len() as u64;
        let mut r = make(bytes, len, None, StrictEnvelope::SpotifyZeroAlign4V1);
        let track_id = r.witness.selected_serial;
        let target = |ts| SeekTo::TimeStamp { ts, track_id };
        r.seek(SeekMode::Accurate, target(3000), 2).unwrap();
        assert!(r.checkpoints.iter().any(|p| p.through == 1600));
        r.seek(SeekMode::Accurate, target(1601), 3).unwrap();
        let packet = r.next_packet().unwrap().unwrap();
        assert_eq!((packet.ts, packet.dur), (1600, 576));
        drain(&mut r).unwrap();
    }

    #[test]
    fn reverse_seek_preserves_limits_and_checks_the_unseen_suffix() {
        let (mut bytes, end) = long_track(include_bytes!("../../fixtures/seek-160k.ogg"), 24);
        *bytes.last_mut().unwrap() ^= 1;
        let profile = StrictEnvelope::SpotifyZeroAlign4V1;
        for fault in ["pages", "packets", "deadline", "crc"] {
            let mut r = make(bytes.clone(), bytes.len() as u64, None, profile);
            let track_id = r.witness.selected_serial;
            let target = |ts| SeekTo::TimeStamp { ts, track_id };
            r.seek(SeekMode::Accurate, target(end * 9 / 10), 2).unwrap();
            let point = *r.checkpoints.iter().rev().find(|p| p.through < end/2).unwrap();
            let mut budget = SeekBudget::new();
            match fault {
                "pages" => r.limits.max_pages = point.pages,
                "packets" => r.limits.max_packets = point.packets,
                "deadline" => budget.started -= std::time::Duration::from_secs(61),
                _ => (),
            }
            let seek = r.seek_with_budget(target(end/2), 3, budget);
            if fault == "crc" {
                seek.unwrap();
                assert_eq!(drain(&mut r).unwrap_err(), StrictFailure::Crc);
            } else {
                assert_eq!(seek.unwrap_err(), StrictFailure::ResourceLimit);
            }
            assert!(!r.witness.source_span_complete() && !r.witness.structurally_complete);
            assert!(r.next_packet().is_err());
        }
    }

    #[test]
    #[ignore = "timed 12-minute seek workload for the release MIPS fixture"]
    fn measure_buffered_long_seeks() {
        use std::time::Instant;

        let mut replay = Vec::new();
        for profile in [StrictEnvelope::Exact, StrictEnvelope::SpotifyZeroAlign4V1] {
            let (bytes, end) = long_track(include_bytes!("../../fixtures/seek-320k.ogg"), 720);
            let len = bytes.len();
            // This optional test also runs in the free RAM of a live DISC.
            assert!(len > 26 * 1024 * 1024 && bytes.capacity() <= 28 * 1024 * 1024);
            let (mut reader, read) = counted(bytes, len as u64, None, profile);
            let track_id = reader.witness.selected_serial;
            for (i, percent) in [90, 80, 90, 80, 90, 80, 90].iter().enumerate() {
                let ts = end * percent / 100;
                let target = SeekTo::TimeStamp { ts, track_id };
                let before = read.load(Ordering::Relaxed);
                let started = Instant::now();
                let seek = reader.seek(SeekMode::Accurate, target, i as u64 + 2).unwrap();
                let micros = started.elapsed().as_micros();
                let delta = read.load(Ordering::Relaxed) - before;
                let packet = reader.next_packet().unwrap().unwrap();
                assert_eq!(packet.ts, seek.actual_ts);
                assert!(packet.ts <= ts && packet.ts + packet.dur >= ts);
                assert!(!reader.witness.prefix_verified && !reader.witness.structurally_complete);
                let sample = (packet.ts, packet.dur, packet.data);
                if profile == StrictEnvelope::Exact {
                    replay.push(sample);
                    assert!(delta > len * 3 / 4);
                } else {
                    assert_eq!(sample, replay[i]);
                    if i > 0 { assert!(delta < len / 16); }
                }
                println!("seek_fixture profile={:?} index={} percent={} total_bytes={} read_bytes={} elapsed_us={}",
                    profile, i, percent, len, delta, micros);
            }
        }
    }

    #[test]
    fn realistic_160k_and_320k_long_tracks_seek_and_restore_at_ninety_percent() {
        for seed in [include_bytes!("../../fixtures/seek-160k.ogg").as_slice(),
            include_bytes!("../../fixtures/seek-320k.ogg").as_slice()] {
            for seconds in [240,720] {
                let (bytes,end)=long_track(seed,seconds);
                let bitrate=bytes.len() as u64*8/seconds;
                assert!((150_000..=170_000).contains(&bitrate)||(300_000..=340_000).contains(&bitrate));
                for restore in [false,true] {
                    let mut reader=make(bytes.clone(),bytes.len() as u64,None,StrictEnvelope::Exact);
                    if !restore { for _ in 0..100 {reader.next_packet().unwrap().unwrap();} }
                    let serial=reader.witness.selected_serial;let target=end*9/10;
                    let sought=reader.seek(SeekMode::Accurate,SeekTo::TimeStamp {ts:target,track_id:serial},2).unwrap();
                    assert_eq!(sought.required_ts,target);
                    let packet=reader.next_packet().unwrap().unwrap();
                    assert!(packet.ts<=target&&packet.ts+packet.dur>=target);
                    assert!(reader.witness.pages_verified>256&&reader.witness.bytes_verified>4*1024*1024);
                    assert!(reader.witness.failure.is_none());
                    assert!(!reader.witness.prefix_verified&&!reader.witness.source_span_complete());
                    // Continue through EOS: successful replay never certifies a skipped prefix.
                    drain(&mut reader).unwrap();
                    assert!(reader.witness.eos_observed&&!reader.witness.structurally_complete);
                }
            }
        }
    }

    #[test]
    fn seek_replay_stops_at_its_budget_without_certifying_completion() {
        let mut reader=make(RAW.to_vec(),RAW.len() as u64,None,StrictEnvelope::Exact);
        let serial=reader.witness.selected_serial;
        let mut budget=SeekBudget::new();
        budget.started-=std::time::Duration::from_secs(60);
        assert_eq!(reader.seek_with_budget(SeekTo::TimeStamp {ts:u64::MAX/2,track_id:serial},2,budget)
            .unwrap_err(),StrictFailure::ResourceLimit);
        assert!(!reader.witness().structurally_complete);
        assert!(!reader.witness().source_span_complete());
        assert!(reader.next_packet().is_err());
    }

    #[test]
    fn geometry_covers_every_deficit_and_checked_overflow() {
        for (end, tail) in [(1, 0), (2, 3), (3, 2), (4, 1)] {
            assert_eq!(spotify_zero_align4_tail(end, end + tail), if tail == 0 {None} else {Some(tail as u8)});
            assert_eq!(spotify_zero_align4_tail(end, end + 4), None);
        }
        assert_eq!(spotify_zero_align4_tail(u64::MAX, u64::MAX), None);
        assert_eq!(spotify_zero_align4_tail(u64::MAX - 166, u64::MAX), None);
        assert_eq!(spotify_zero_align4_tail(u64::MAX - 167, u64::MAX - 166), None);
        assert_eq!(spotify_zero_align4_tail(0, 0), None);
    }

    #[test]
    fn actual_reader_exact_and_native_empty_tail_preserve_ogg_counts() {
        let mut plain = make(RAW.to_vec(), RAW.len() as u64, None, StrictEnvelope::Exact);
        let expected = drain(&mut plain).unwrap();
        let exact = plain.witness();
        assert!(exact.source_span_complete() && exact.structurally_complete);
        assert_eq!(exact.envelope_profile, StrictEnvelope::Exact);
        assert_eq!(exact.envelope_tail, 0);
        assert_eq!(exact.bytes_verified, RAW.len() as u64);
        assert_ne!((167 + exact.bytes_verified) % 4, 0); // Exact acceptance needs no alignment.
        let mut native = make(RAW.to_vec(), RAW.len() as u64, None, StrictEnvelope::SpotifyZeroAlign4V1);
        assert_eq!(drain(&mut native).unwrap(), expected);
        let witness = native.witness();
        assert!(witness.source_span_complete() && witness.structurally_complete);
        assert_eq!(witness.envelope_tail, 0);
        assert_eq!(witness.pages_verified, exact.pages_verified);
        assert_eq!(witness.bytes_verified, exact.bytes_verified);
    }

    #[test]
    fn actual_reader_native_three_zero_tail_proves_full_original_span() {
        assert_eq!(spotify_zero_align4_tail(RAW.len() as u64, RAW.len() as u64 + 3), Some(3));
        let mut plain = make(RAW.to_vec(), RAW.len() as u64, None, StrictEnvelope::Exact);
        let expected = drain(&mut plain).unwrap();
        let mut native = make(padded(&[0, 0, 0]), RAW.len() as u64 + 3, None, StrictEnvelope::SpotifyZeroAlign4V1);
        assert_eq!(drain(&mut native).unwrap(), expected);
        let witness = native.witness();
        assert_eq!(witness.envelope_profile, StrictEnvelope::SpotifyZeroAlign4V1);
        assert_eq!(witness.source_span_length, RAW.len() as u64 + 3);
        assert_eq!(witness.bytes_verified, RAW.len() as u64);
        assert_eq!(witness.envelope_tail, 3);
        assert!(witness.envelope_tail_verified && witness.source_eof_verified && witness.source_span_complete());
        assert!(witness.eos_observed && witness.packet_queue_drained && witness.structurally_complete);
        assert_eq!(witness.pages_verified, plain.witness().pages_verified);
        assert_eq!(witness.packets_returned, plain.witness().packets_returned);
        assert_eq!(witness.eos_granule, plain.witness().eos_granule);
        assert!(!witness.decoder_integrity_verified);
    }

    #[test]
    fn actual_reader_refuses_plain_trailing_zero_and_native_invalid_tails() {
        let length = RAW.len() as u64;
        refused(padded(&[0]), length + 1, None, StrictEnvelope::Exact, StrictFailure::UnsupportedLayout);
        refused(padded(&[0, 0, 0]), length + 3, None, StrictEnvelope::Exact, StrictFailure::UnsupportedLayout);
        for (bytes, declared) in [(padded(&[0, 1, 0]), length + 3),
            (padded(&[0, 0]), length + 3), (padded(&[0]), length + 1),
            (padded(&[0, 0, 0, 0]), length + 4), (padded(&[0, 0, 0, 7]), length + 3)] {
            refused(bytes, declared, None, StrictEnvelope::SpotifyZeroAlign4V1, StrictFailure::UnsupportedLayout);
        }
        // An exact claimed end cannot hide even a zero byte in the underlying source.
        refused(padded(&[0]), length, None, StrictEnvelope::SpotifyZeroAlign4V1, StrictFailure::UnsupportedLayout);
    }

    #[test]
    fn actual_reader_io_at_suffix_or_eof_never_commits_proof() {
        let length = RAW.len() as u64;
        for boundary in [length, length + 3] {
            refused(padded(&[0, 0, 0]), length + 3, Some(boundary), StrictEnvelope::SpotifyZeroAlign4V1, StrictFailure::Io);
        }
    }

    #[test]
    fn actual_reader_cancel_clears_completed_source_proof() {
        let mut reader = make(padded(&[0, 0, 0]), RAW.len() as u64 + 3, None, StrictEnvelope::SpotifyZeroAlign4V1);
        drain(&mut reader).unwrap();
        assert!(reader.witness().source_span_complete());
        reader.cancel();
        let witness = reader.witness();
        assert_eq!(witness.failure, Some(StrictFailure::Cancelled));
        assert!(!witness.source_span_complete() && !witness.envelope_tail_verified && !witness.source_eof_verified);
        assert!(matches!(reader.next_packet(),Err(StrictFailure::Cancelled)));
    }

    #[test]
    fn actual_reader_zero_seek_preserves_profile_and_reproves_each_generation() {
        let mut reader = make(padded(&[0, 0, 0]), RAW.len() as u64 + 3, None, StrictEnvelope::SpotifyZeroAlign4V1);
        let expected = drain(&mut reader).unwrap();
        let serial = reader.witness().selected_serial;
        reader.seek(SeekMode::Accurate, SeekTo::TimeStamp {ts: 0, track_id: serial}, 2).unwrap();
        let fresh = reader.witness();
        assert_eq!(fresh.envelope_profile, StrictEnvelope::SpotifyZeroAlign4V1);
        assert_eq!(fresh.generation, 2);
        assert!(!fresh.source_span_complete() && !fresh.envelope_tail_verified && !fresh.source_eof_verified);
        assert_eq!(drain(&mut reader).unwrap(), expected);
        assert!(reader.witness().source_span_complete());
        assert_eq!(reader.seek(SeekMode::Accurate, SeekTo::TimeStamp {ts: 0, track_id: serial}, 2).unwrap_err(), StrictFailure::InvalidGeneration);
        assert!(!reader.witness().source_span_complete());
    }
}
