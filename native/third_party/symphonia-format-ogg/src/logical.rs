// Symphonia
// Copyright (c) 2019-2022 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::VecDeque;

use symphonia_core::codecs::CodecParameters;
use symphonia_core::errors::{decode_error, Result};
use symphonia_core::formats::Packet;

use super::common::SideData;
use super::mappings::Mapper;
use super::mappings::{MapResult, PacketParser};
use super::page::Page;

use log::{debug, warn};

#[allow(dead_code)]
#[derive(Copy, Clone, Debug)]
struct Bound {
    seq: u32,
    ts: u64,
    delay: u64,
}

#[allow(dead_code)]
#[derive(Copy, Clone)]
struct PageInfo {
    seq: u32,
    absgp: u64,
}

// Between the first timed audio page and EOS, the setup, start bound and
// codec parameters are fixed. Only the preceding page and block vary at a
// fully drained packet boundary. Never retain encoded audio in the index.
#[derive(Copy, Clone)]
pub(crate) struct AudioBoundary {
    previous: PageInfo,
    block_exp: u8,
}

#[derive(Default)]
pub struct InspectState {
    bound: Option<Bound>,
    parser: Option<Box<dyn PacketParser>>,
}

pub struct LogicalStream {
    mapper: Box<dyn Mapper>,
    packets: VecDeque<Packet>,
    part_buf: Vec<u8>,
    part_len: usize,
    prev_page_info: Option<PageInfo>,
    start_bound: Option<Bound>,
    end_bound: Option<Bound>,
    gapless: bool,
    // Used only by the opt-in strict path: comment -> setup -> audio.
    strict_header_stage: u8,
    strict_previous_audio_granule: Option<u64>,
    strict_audio_packet_seen: bool,
}

impl LogicalStream {
    const MAX_PACKET_LEN: usize = 16 * 1024 * 1024;

    pub fn new(mapper: Box<dyn Mapper>, gapless: bool) -> Self {
        LogicalStream {
            mapper,
            packets: Default::default(),
            part_buf: Default::default(),
            part_len: 0,
            prev_page_info: None,
            start_bound: None,
            end_bound: None,
            gapless,
            strict_header_stage: 0,
            strict_previous_audio_granule: None,
            strict_audio_packet_seen: false,
        }
    }

    /// Reset the logical stream after a page discontinuity.
    pub fn reset(&mut self) {
        self.part_len = 0;
        self.prev_page_info = None;
        self.packets.clear();
        self.mapper.reset();
    }

    /// Returns true if the stream is ready.
    pub fn is_ready(&self) -> bool {
        self.mapper.is_ready()
    }

    /// Get the `CodecParameters` for the logical stream.
    pub fn codec_params(&self) -> &CodecParameters {
        self.mapper.codec_params()
    }

    /// Reads a page.
    pub fn read_page(&mut self, page: &Page<'_>) -> Result<Vec<SideData>> {
        self.read_page_impl(page, false, Self::MAX_PACKET_LEN)
    }

    pub fn read_page_strict(&mut self, page: &Page<'_>, max_packet_bytes: usize) -> Result<Vec<SideData>> {
        self.read_page_impl(page, true, max_packet_bytes)
    }

    fn read_page_impl(&mut self, page: &Page<'_>, strict: bool, max_packet_bytes: usize) -> Result<Vec<SideData>> {
        if strict {
            if let Some(last) = self.prev_page_info {
                if page.header.sequence != last.seq.wrapping_add(1) {
                    return decode_error("ogg: strict page sequence");
                }
            }
            if page.header.is_continuation != (self.part_len != 0) {
                return decode_error("ogg: strict packet continuation");
            }
        }
        // Side data vector. This will not allocate unless data is pushed to it (normal case).
        let mut side_data = Vec::new();

        // If the last sequence number is available, detect non-monotonicity and discontinuities
        // in the stream. In these cases, clear any partial packet data.
        if let Some(last_ts) = &self.prev_page_info.filter(|_| !strict) {
            if page.header.sequence < last_ts.seq {
                warn!("detected stream page non-monotonicity");
                self.part_len = 0;
            }
            else if page.header.sequence - last_ts.seq > 1 {
                warn!(
                    "detected stream discontinuity of {} page(s)",
                    page.header.sequence - last_ts.seq
                );
                self.part_len = 0;
            }
        }

        self.prev_page_info =
            Some(PageInfo { seq: page.header.sequence, absgp: page.header.absgp });

        let mut iter = page.packets();

        // If there is partial packet data buffered, a continuation page is expected.
        if !page.header.is_continuation && self.part_len > 0 {
            warn!("expected a continuation page");

            // Clear partial packet data.
            self.part_len = 0;
        }

        // If there is no partial packet data buffered, a continuation page is not expected.
        if page.header.is_continuation && self.part_len == 0 {
            // If the continuation page contains packets, drop the first packet since it would
            // require partial packet data to be complete. Otherwise, ignore this page entirely.
            if page.num_packets() > 0 {
                warn!("unexpected continuation page, ignoring incomplete first packet");
                iter.next();
            }
            else {
                warn!("unexpected continuation page, ignoring page");
                return Ok(side_data);
            }
        }

        let num_prev_packets = self.packets.len();

        for buf in &mut iter {
            if strict && self.part_len.checked_add(buf.len()).map_or(true, |n| n > max_packet_bytes) {
                return decode_error("ogg: strict packet bound");
            }
            // Get a packet with data from the partial packet buffer, the page, or both.
            let data = self.get_packet(buf);

            // Perform packet mapping. If the packet contains stream data, queue it onto the packet
            // queue. If it contains side data, then add it to the side data list. Ignore other
            // types of packet data.
            match self.mapper.map_packet(&data) {
                Ok(MapResult::StreamData { dur }) => {
                    if strict && self.strict_header_stage != 2 {
                        return decode_error("ogg: strict header order");
                    }
                    // Vorbis lapping legitimately yields zero duration for the first packet.
                    // Later zero durations mean the timing parser could not validate the mode.
                    if strict {
                        if self.strict_audio_packet_seen && dur == 0 {
                            return decode_error("ogg: strict invalid audio timing");
                        }
                        self.strict_audio_packet_seen = true;
                    }
                    // Create a packet.
                    self.packets.push_back(Packet::new_from_boxed_slice(
                        page.header.serial,
                        0,
                        dur,
                        data,
                    ));
                }
                Ok(MapResult::SideData { data }) => {
                    if strict {
                        if self.strict_header_stage != 0 { return decode_error("ogg: strict header order"); }
                        self.strict_header_stage = 1;
                    }
                    side_data.push(data);
                }
                Ok(MapResult::Setup) if strict => {
                    if self.strict_header_stage != 1 || self.mapper.make_parser().is_none() {
                        return decode_error("ogg: strict invalid setup");
                    }
                    self.strict_header_stage = 2;
                }
                Ok(MapResult::Unknown) if strict => return decode_error("ogg: strict unknown packet"),
                Err(e) if strict => return Err(e),
                Err(e) => {
                    warn!("mapping packet failed ({}), skipping", e)
                }
                _ => (),
            }
        }

        // If the page contains partial packet data, then save the partial packet data for later
        // as the packet will be completed on a later page.
        if let Some(buf) = iter.partial_packet() {
            if strict && self.part_len.checked_add(buf.len()).map_or(true, |n| n > max_packet_bytes) {
                return decode_error("ogg: strict packet bound");
            }
            if strict { self.save_partial_packet_strict(buf, max_packet_bytes)?; }
            else { self.save_partial_packet(buf)?; }
        }

        // The number of packets from this page that were queued.
        let num_new_packets = self.packets.len() - num_prev_packets;

        if strict {
            if num_new_packets > 0 {
                // These durations came from map_packet on the assembled packet bytes. Do not
                // reparse fragments or infer duration from a public track duration.
                let mut duration = 0u64;
                for packet in self.packets.iter().rev().take(num_new_packets) {
                    duration = match duration.checked_add(packet.dur) {
                        Some(value) => value,
                        None => return decode_error("ogg: strict invalid granule"),
                    };
                }
                let previous = self.strict_previous_audio_granule;
                self.validate_strict_granule(page, duration)?;
                self.apply_strict_timing(page, duration, previous)?;
            }
            else {
                // No complete packet means no granule, including continuation-only pages.
                // Complete Vorbis header packets have GP0. EOS must complete an audio packet.
                let expected = if page.num_packets() == 0 { u64::MAX } else { 0 };
                if page.header.is_last_page || page.header.absgp != expected ||
                    (self.strict_audio_packet_seen && page.num_packets() != 0) {
                    return decode_error("ogg: strict invalid granule");
                }
            }
        }

        if num_new_packets > 0 {
            // Get the start delay.
            let start_delay = self.start_bound.as_ref().map_or(0, |b| b.delay);

            // Assign timestamps by first calculating the timestamp of one past the last sample in
            // in the last packet of this page, add the start delay.
            let mut page_end_ts =
                self.mapper.absgp_to_ts(page.header.absgp).saturating_add(start_delay);

            // If this is the last page, then add the end delay to the timestamp.
            if page.header.is_last_page {
                let end_delay = self.end_bound.as_ref().map_or(0, |b| b.delay);
                page_end_ts = page_end_ts.saturating_add(end_delay);
            }

            // Then, iterate over the newly added packets in reverse order and subtract their
            // cumulative duration at each iteration to get the timestamp of the first sample
            // in each packet.
            let mut page_dur = 0u64;

            for packet in self.packets.iter_mut().rev().take(num_new_packets) {
                page_dur = page_dur.saturating_add(packet.dur);
                packet.ts = page_end_ts.saturating_sub(page_dur);
            }

            if self.gapless {
                for packet in self.packets.iter_mut().rev().take(num_new_packets) {
                    symphonia_core::formats::util::trim_packet(
                        packet,
                        start_delay as u32,
                        self.end_bound.as_ref().map(|b| b.ts),
                    );
                }
            }
        }

        Ok(side_data)
    }

    /// Strict timing uses only the durations produced by mapping whole assembled packets.
    /// Partial-page fragments never reach a second timing parser. Only the last completed-audio
    /// granule is retained across continuation-only pages; no stream or page history is cached.
    fn apply_strict_timing(&mut self, page: &Page<'_>, duration: u64, previous: Option<u64>) -> Result<()> {
        // A first lapping packet may complete alone and produce no frames. Its GP0 cannot
        // establish initial trim for the first positive-duration packet on a later page.
        if self.start_bound.is_none() && duration == 0 { return Ok(()); }
        if self.start_bound.is_none() {
            let (ts, delay) = if page.header.absgp >= duration {
                (page.header.absgp - duration, 0)
            }
            else { (0, duration - page.header.absgp) };
            if delay > u64::from(u32::MAX) { return decode_error("ogg: strict invalid granule"); }
            let bound = Bound { seq: page.header.sequence, ts, delay };
            self.mapper.codec_params_mut().with_start_ts(ts);
            if delay != 0 { self.mapper.codec_params_mut().with_delay(delay as u32); }
            self.start_bound = Some(bound);
        }
        if page.header.is_last_page {
            // A first-and-final audio page has no prior bound; initial trimming already accounts
            // for its shorter granule. With a prior bound, the validated deficit is final padding.
            let padding = match previous {
                Some(last) => last.checked_add(duration).and_then(|end| end.checked_sub(page.header.absgp)),
                None => Some(0),
            }.ok_or(symphonia_core::errors::Error::DecodeError("ogg: strict invalid granule"))?;
            if padding > u64::from(u32::MAX) { return decode_error("ogg: strict invalid granule"); }
            let start = self.start_bound.as_ref().unwrap();
            let end_ts = page.header.absgp.checked_add(if self.gapless { 0 } else { start.delay })
                .ok_or(symphonia_core::errors::Error::DecodeError("ogg: strict invalid granule"))?;
            let block_end = end_ts.checked_add(if self.gapless { 0 } else { padding })
                .ok_or(symphonia_core::errors::Error::DecodeError("ogg: strict invalid granule"))?;
            let params = self.mapper.codec_params_mut();
            if block_end > params.start_ts { params.with_n_frames(block_end - params.start_ts); }
            if padding != 0 { params.with_padding(padding as u32); }
            self.end_bound = Some(Bound { seq: page.header.sequence, ts: end_ts, delay: padding });
        }
        Ok(())
    }

    fn validate_strict_granule(&mut self, page: &Page<'_>, duration: u64) -> Result<()> {
        let granule = page.header.absgp;
        if granule == u64::MAX { return decode_error("ogg: strict invalid granule"); }
        if self.strict_previous_audio_granule.is_none() && duration == 0 {
            if granule != 0 { return decode_error("ogg: strict invalid granule"); }
            return Ok(());
        }
        if let Some(previous) = self.strict_previous_audio_granule {
            let maximum = match previous.checked_add(duration) {
                Some(value) => value,
                None => return decode_error("ogg: strict invalid granule"),
            };
            // Only the terminal page may trim final codec padding. It cannot move behind the
            // previous completed-audio bound or beyond the assembled packet duration.
            if granule < previous || granule > maximum ||
                (!page.header.is_last_page && granule != maximum) {
                return decode_error("ogg: strict invalid granule");
            }
        }
        else if page.header.is_last_page && granule > duration {
            return decode_error("ogg: strict invalid granule");
        }
        // A first nonterminal page may establish an initial offset/trim, as the upstream
        // inspect_start_page does. Subsequent pages are constrained to that exact baseline.
        self.strict_previous_audio_granule = Some(granule);
        Ok(())
    }

    pub fn strict_partial_packet_len(&self) -> usize { self.part_len }

    pub(crate) fn audio_boundary(&mut self) -> Option<AudioBoundary> {
        let previous = self.prev_page_info?;
        if self.start_bound.is_none() || self.end_bound.is_some() || self.part_len != 0 ||
            self.has_packets() || self.strict_previous_audio_granule != Some(previous.absgp) {
            return None;
        }
        Some(AudioBoundary { previous, block_exp: *self.mapper.previous_vorbis_block_exp()? })
    }

    pub(crate) fn restore_boundary(&mut self, boundary: AudioBoundary) -> Option<()> {
        *self.mapper.previous_vorbis_block_exp()? = boundary.block_exp;
        self.packets.clear();
        self.part_len = 0;
        self.prev_page_info = Some(boundary.previous);
        self.strict_previous_audio_granule = Some(boundary.previous.absgp);
        Some(())
    }

    /// Returns true if the logical stream has packets buffered.
    pub fn has_packets(&self) -> bool {
        !self.packets.is_empty()
    }

    /// Examine, but do not consume, the next packet.
    pub fn peek_packet(&self) -> Option<&Packet> {
        self.packets.front()
    }

    /// Consumes and returns the next packet.
    pub fn next_packet(&mut self) -> Option<Packet> {
        self.packets.pop_front()
    }

    /// Consumes the next packet.
    pub fn consume_packet(&mut self) {
        self.packets.pop_front();
    }

    /// Examine the first page of the non-setup codec bitstream to obtain the start time and start
    /// delay parameters.
    pub fn inspect_start_page(&mut self, page: &Page<'_>) {
        if self.start_bound.is_some() {
            debug!("start page already found");
            return;
        }

        let mut parser = match self.mapper.make_parser() {
            Some(parser) => parser,
            _ => {
                debug!("failed to make start bound packet parser");
                return;
            }
        };

        // Calculate the page duration.
        let mut page_dur = 0u64;

        for buf in page.packets() {
            page_dur = page_dur.saturating_add(parser.parse_next_packet_dur(buf));
        }

        let page_end_ts = self.mapper.absgp_to_ts(page.header.absgp);

        // If the page timestamp is >= the page duration, then the stream starts at timestamp 0 or
        // a positive start time.
        let bound = if page_end_ts >= page_dur {
            Bound { seq: page.header.sequence, ts: page_end_ts - page_dur, delay: 0 }
        }
        else {
            // If the page timestamp < the page duration, then the difference is the start delay.
            Bound { seq: page.header.sequence, ts: 0, delay: page_dur - page_end_ts }
        };

        // Update codec parameters.
        let codec_params = self.mapper.codec_params_mut();

        codec_params.with_start_ts(bound.ts);

        if bound.delay > 0 {
            codec_params.with_delay(bound.delay as u32);
        }

        // Update start bound.
        self.start_bound = Some(bound);
    }

    /// Examines one or more of the last pages of the codec bitstream to obtain the end time and
    /// end delay parameters. To obtain the end delay, at a minimum, the last two pages are
    /// required. The state returned by each iteration of this function should be passed into the
    /// subsequent iteration.
    pub fn inspect_end_page(&mut self, mut state: InspectState, page: &Page<'_>) -> InspectState {
        if self.end_bound.is_some() {
            debug!("end page already found");
            return state;
        }

        // Get and/or create the sniffer state.
        let parser = match &mut state.parser {
            Some(parser) => parser,
            None => {
                state.parser = self.mapper.make_parser();

                if let Some(parser) = &mut state.parser {
                    parser
                }
                else {
                    debug!("failed to make end bound packet parser");
                    return state;
                }
            }
        };

        let start_delay = self.start_bound.as_ref().map_or(0, |b| b.delay);

        // The actual page end timestamp is the absolute granule position + the start delay.
        let page_end_ts = self
            .mapper
            .absgp_to_ts(page.header.absgp)
            .saturating_add(if self.gapless { 0 } else { start_delay });

        // Calculate the page duration. Note that even though only the last page uses this duration,
        // it is important to feed the packet parser so that the first packet of the final page
        // doesn't have a duration of 0 due to lapping on some codecs.
        let mut page_dur = 0u64;

        for buf in page.packets() {
            page_dur = page_dur.saturating_add(parser.parse_next_packet_dur(buf));
        }

        // The end delay can only be determined if this is the last page, and the timstamp of the
        // second last page is known.
        let end_delay = if page.header.is_last_page {
            if let Some(last_bound) = &state.bound {
                // The real ending timestamp of the decoded data is the timestamp of the previous
                // page plus the decoded duration of this page.
                let actual_page_end_ts = last_bound.ts.saturating_add(page_dur);

                // Any samples after the stated timestamp of this page are considered delay samples.
                actual_page_end_ts.saturating_sub(page_end_ts)
            }
            else {
                // Don't have the timestamp of the previous page so it is not possible to
                // calculate the end delay.
                0
            }
        }
        else {
            // Only the last page can have an end delay.
            0
        };

        let bound = Bound { seq: page.header.sequence, ts: page_end_ts, delay: end_delay };

        // If this is the last page, update the codec parameters.
        if page.header.is_last_page {
            let codec_params = self.mapper.codec_params_mut();

            // Do not report the end delay if gapless is enabled.
            let block_end_ts = bound.ts + if self.gapless { 0 } else { bound.delay };

            if block_end_ts > codec_params.start_ts {
                codec_params.with_n_frames(block_end_ts - codec_params.start_ts);
            }

            if bound.delay > 0 {
                codec_params.with_padding(bound.delay as u32);
            }

            self.end_bound = Some(bound)
        }

        // Update the state's bound.
        state.bound = Some(bound);

        state
    }

    /// Examine a page and return the start and end timestamps as a tuple.
    pub fn inspect_page(&mut self, page: &Page<'_>) -> (u64, u64) {
        // Get the start delay.
        let start_delay = self.start_bound.as_ref().map_or(0, |b| b.delay);

        // Get the cumulative duration of all packets within this page.
        let mut page_dur = 0u64;

        if let Some(mut parser) = self.mapper.make_parser() {
            for buf in page.packets() {
                page_dur = page_dur.saturating_add(parser.parse_next_packet_dur(buf));
            }
        }

        // If this is the final page, get the end delay.
        let end_delay = if page.header.is_last_page {
            self.end_bound.as_ref().map_or(0, |b| b.delay)
        }
        else {
            0
        };

        // The total delay.
        let delay = start_delay + end_delay;

        // Add the total delay to the page end timestamp.
        let page_end_ts = self.mapper.absgp_to_ts(page.header.absgp).saturating_add(delay);

        // Get the page start timestamp of the page by subtracting the cumulative packet duration.
        let page_start_ts = page_end_ts.saturating_sub(page_dur);

        if !self.gapless {
            // If gapless playback is disabled, then report the start and end timestamps with the
            // delays incorporated.
            (page_start_ts, page_end_ts)
        }
        else {
            // If gapless playback is enabled, report the start and end timestamps without the
            // delays.
            (page_start_ts.saturating_sub(delay), page_end_ts.saturating_sub(delay))
        }
    }

    fn get_packet(&mut self, packet_buf: &[u8]) -> Box<[u8]> {
        if self.part_len == 0 {
            Box::from(packet_buf)
        }
        else {
            let mut buf = vec![0u8; self.part_len + packet_buf.len()];

            // Split packet buffer into two portions: saved and new.
            let (vec0, vec1) = buf.split_at_mut(self.part_len);

            // Copy and consume the saved partial packet.
            vec0.copy_from_slice(&self.part_buf[..self.part_len]);
            self.part_len = 0;

            // Read the remainder of the partial packet from the page.
            vec1.copy_from_slice(packet_buf);

            buf.into_boxed_slice()
        }
    }

    fn save_partial_packet_strict(&mut self, buf: &[u8], limit: usize) -> Result<()> {
        let length = self.part_len.checked_add(buf.len())
            .ok_or(symphonia_core::errors::Error::DecodeError("ogg: strict packet bound"))?;
        if length > limit { return decode_error("ogg: strict packet bound"); }
        if length > self.part_buf.len() {
            let size = ((length + (8 * 1024 - 1)) & !(8 * 1024 - 1)).min(limit);
            // Exact-sized fresh storage avoids Vec geometric capacity growth beyond the strict
            // bound. Only the one unfinished packet is copied; no page/stream history is saved.
            let mut storage = vec![0u8; size];
            storage[..self.part_len].copy_from_slice(&self.part_buf[..self.part_len]);
            self.part_buf = storage;
        }
        self.part_buf[self.part_len..length].copy_from_slice(buf);
        self.part_len = length;
        Ok(())
    }

    fn save_partial_packet(&mut self, buf: &[u8]) -> Result<()> {
        let new_part_len = self.part_len + buf.len();

        if new_part_len > self.part_buf.len() {
            // Do not exceed an a certain limit to prevent unbounded memory growth.
            if new_part_len > LogicalStream::MAX_PACKET_LEN {
                return decode_error("ogg: packet buffer would exceed max size");
            }

            // New partial packet buffer size, rounded up to the nearest 8K block.
            let new_buf_len = (new_part_len + (8 * 1024 - 1)) & !(8 * 1024 - 1);
            debug!("grow packet buffer to {} bytes", new_buf_len);

            self.part_buf.resize(new_buf_len, Default::default());
        }

        self.part_buf[self.part_len..new_part_len].copy_from_slice(buf);
        self.part_len = new_part_len;

        Ok(())
    }
}
