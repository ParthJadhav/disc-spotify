use std::{
    collections::HashMap,
    fmt, fs,
    fs::File,
    future::Future,
    io::{self, Read, Seek, SeekFrom},
    mem,
    pin::Pin,
    process::exit,
    sync::Mutex,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    thread,
    time::{Duration, Instant},
};

#[cfg(feature = "passthrough-decoder")]
use crate::decoder::PassthroughDecoder;
use crate::{
    audio::{
        AudioDecrypt, AudioFetchParams, AudioFile, LoadCancellation, StreamLoaderController,
        WeakLoadCancellation,
    },
    audio_backend::{Sink, SinkResult},
    config::{Bitrate, NormalisationMethod, NormalisationType, PlayerConfig},
    convert::Converter,
    core::{Error, Session, SpotifyId, SpotifyUri, audio_key::AudioKeyError, util::SeqGenerator},
    decoder::{AudioDecoder, AudioPacket, AudioPacketPosition, DecoderError, DecoderStructuralEvidence, DecoderTerminalDiagnostic, SymphoniaDecoder, strict_failure_code},
    local_file::{LocalFileLookup, create_local_file_lookup},
    metadata::audio::{AudioFileFormat, AudioFiles, AudioItem},
    mixer::VolumeGetter,
};
use futures_util::{
    FutureExt, StreamExt, future, future::FusedFuture, stream::futures_unordered::FuturesUnordered,
};
use librespot_metadata::{audio::UniqueFields, track::Tracks};

use symphonia::core::io::MediaSource;
use symphonia::core::probe::Hint;
use tokio::sync::{mpsc, oneshot};

use crate::SAMPLES_PER_SECOND;

const PRELOAD_NEXT_TRACK_BEFORE_END_DURATION_MS: u32 = 30000;
pub const DB_VOLTAGE_RATIO: f64 = 20.0;
pub const PCM_AT_0DBFS: f64 = 1.0;

// Spotify inserts a custom Ogg packet at the start with custom metadata values, that you would
// otherwise expect in Vorbis comments. This packet isn't well-formed and players may balk at it.
const SPOTIFY_OGG_HEADER_END: u64 = 0xa7;

const LOAD_HANDLES_POISON_MSG: &str = "load handles mutex should not be poisoned";

pub type PlayerResult = Result<(), Error>;

pub struct Player {
    commands: Option<mpsc::UnboundedSender<PlayerCommand>>,
    thread_handle: Option<thread::JoinHandle<()>>,
    load_cancellations: Arc<LoadCancellations>,
}

/// Weak registrations do not retain a decoder, loader, Session or Player.
#[derive(Default)]
struct LoadCancellations {
    tokens: Mutex<Vec<WeakLoadCancellation>>,
    current: Mutex<Option<WeakLoadCancellation>>,
}
impl LoadCancellations {
    fn register(&self, token: &LoadCancellation) {
        let mut tokens = self
            .tokens
            .lock()
            .expect("load cancellation registry poisoned");
        tokens.retain(|token| token.upgrade().is_some());
        tokens.push(token.downgrade());
    }
    fn set_current(&self, token: &LoadCancellation) {
        *self
            .current
            .lock()
            .expect("current cancellation registry poisoned") = Some(token.downgrade());
    }
    fn current_cancelled(&self) -> bool {
        self.current
            .lock()
            .expect("current cancellation registry poisoned")
            .as_ref()
            .and_then(WeakLoadCancellation::upgrade)
            .is_some_and(|token| token.is_cancelled())
    }
    fn cancel_all(&self) {
        // Never hold the registry mutex while cancellation takes a reader predicate mutex.
        let live = {
            let mut tokens = self
                .tokens
                .lock()
                .expect("load cancellation registry poisoned");
            tokens.retain(|token| token.upgrade().is_some());
            tokens
                .iter()
                .filter_map(WeakLoadCancellation::upgrade)
                .collect::<Vec<_>>()
        };
        for token in live {
            token.cancel();
        }
    }
}
struct LoadCancelGuard {
    token: LoadCancellation,
    armed: bool,
}
impl LoadCancelGuard {
    fn new(token: LoadCancellation) -> Self {
        Self { token, armed: true }
    }
    fn disarm(&mut self) {
        self.armed = false;
    }
}
impl Drop for LoadCancelGuard {
    fn drop(&mut self) {
        if self.armed {
            self.token.cancel();
        }
    }
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum SinkStatus {
    Running,
    Closed,
    TemporarilyClosed,
}

pub type SinkEventCallback = Box<dyn Fn(SinkStatus) + Send>;
/// A synchronous observer. Must return promptly, without I/O or player commands.
/// Borrows each event so a bounded local status cache needs no extra event queue.
pub type PlayerEventCallback = Box<dyn Fn(&PlayerEvent) + Send>;

struct PlayerInternal {
    session: Session,
    config: PlayerConfig,
    commands: mpsc::UnboundedReceiver<PlayerCommand>,
    load_handles: Arc<Mutex<HashMap<thread::ThreadId, thread::JoinHandle<()>>>>,
    load_cancellations: Arc<LoadCancellations>,

    state: PlayerState,
    preload: PlayerPreload,
    sink: Box<dyn Sink>,
    sink_status: SinkStatus,
    seeked_request: Option<u64>,
    sink_event_callback: Option<SinkEventCallback>,
    event_callback: Option<PlayerEventCallback>,
    volume_getter: Box<dyn VolumeGetter + Send>,
    event_senders: Vec<mpsc::UnboundedSender<PlayerEvent>>,
    converter: Converter,

    normalisation_integrators: [f64; 2],
    normalisation_peaks: [f64; 2],
    normalisation_channel: usize,
    normalisation_knee_factor: f64,

    auto_normalise_as_album: bool,

    player_id: usize,
    play_request_id_generator: SeqGenerator<u64>,
    last_progress_update: Instant,

    local_file_lookup: Arc<LocalFileLookup>,
}

static PLAYER_COUNTER: AtomicUsize = AtomicUsize::new(0);

enum PlayerCommand {
    Load {
        cancellation: LoadCancellation,
        prepared: Option<PreparedAudio>,
        track_id: SpotifyUri,
        play: bool,
        position_ms: u32,
    },
    Preload {
        track_id: SpotifyUri,
    },
    Play,
    Pause,
    Stop,
    StopWithCompletion(oneshot::Sender<Result<(), ()>>),
    FixtureSinkPacket(Vec<f64>, oneshot::Sender<()>),
    FixtureDecoder(AudioItem, Vec<FixtureDecoderStep>, oneshot::Sender<Result<(), ()>>),
    FixtureReuseDecoder(Vec<FixtureDecoderStep>, oneshot::Sender<Result<(), ()>>),
    FixtureStrictOgg(AudioItem, Vec<u8>, u64, u32, bool, Option<FixtureSeekSource>, oneshot::Sender<Result<(), ()>>),
    FixtureReuseStrictOgg(Vec<u8>, u64, oneshot::Sender<Result<(), ()>>),
    Seek(u32),
    SetSession(Session),
    AddEventSender(mpsc::UnboundedSender<PlayerEvent>),
    SetSinkEventCallback(Option<SinkEventCallback>),
    SetEventCallback(Option<PlayerEventCallback>),
    EmitVolumeChangedEvent(u16),
    SetAutoNormaliseAsAlbum(bool),
    EmitSessionDisconnectedEvent {
        connection_id: String,
        user_name: String,
    },
    EmitSessionConnectedEvent {
        connection_id: String,
        user_name: String,
    },
    EmitSessionClientChangedEvent {
        client_id: String,
        client_name: String,
        client_brand_name: String,
        client_model_name: String,
    },
    EmitFilterExplicitContentChangedEvent(bool),
    EmitShuffleChangedEvent(bool),
    EmitRepeatChangedEvent {
        context: bool,
        track: bool,
    },
    EmitAutoPlayChangedEvent(bool),
}

/// Decoder exhaustion is a reported terminal condition, not intact-container certification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalReason {
    DecoderExhausted,
    ReadFailure,
    DecodeFailure,
    SampleFailure,
    ExplicitSkip,
    SinkFailure,
    SinkStopFailure,
}

// Diagnostic-only codes: reason 1=EOF,2=read,3=decode,4=sample,5=skip,6=sink,7=stop.
// Origin 1=next_packet error,2=decoder EOF,3=other terminal. No private IDs/text.
fn terminal_diagnostic_line(reason: TerminalReason, error: Option<&DecoderError>, d: DecoderTerminalDiagnostic) -> String {
    let reason_code = match reason {
        TerminalReason::DecoderExhausted => 1,
        TerminalReason::ReadFailure => 2,
        TerminalReason::DecodeFailure => 3,
        TerminalReason::SampleFailure => 4,
        TerminalReason::ExplicitSkip => 5,
        TerminalReason::SinkFailure => 6,
        TerminalReason::SinkStopFailure => 7,
    };
    let origin_code = if error.is_some() {1} else if reason == TerminalReason::DecoderExhausted {2} else {3};
    let error_code = error.map_or(0, DecoderError::terminal_code);
    let error_strict_code = strict_failure_code(error.and_then(|error| match error {
        DecoderError::StrictOgg(failure) => Some(*failure),
        _ => None,
    }));
    let number = |value: Option<u64>| value.map_or_else(|| "null".to_owned(), |value| value.to_string());
    let flag = |value: Option<bool>| value.map_or("null", |value| if value {"true"} else {"false"});
    format!(concat!("{{\"event\":\"disc_terminal_diagnostic_v4\",\"diagnostic_only\":true,\"original_reason_code\":{},\"origin_code\":{},",
        "\"packet_error_code\":{},\"packet_strict_failure_code\":{},\"diagnostic_available\":{},\"strict_mode\":{},",
        "\"witness_available\":{},\"bound_request_present\":{},\"bound_request_matches\":{},\"proof_epoch_nonzero\":{},",
        "\"witness_generation_matches\":{},\"complete_for_request\":{},\"decoder_error_code\":{},\"decoder_strict_failure_code\":{},",
        "\"witness_failure_code\":{},\"bytes_verified\":{},\"pages_verified\":{},\"packets_returned\":{},\"eos_granule\":{},",
        "\"eos_observed\":{},\"packet_queue_drained\":{},\"prefix_verified\":{},\"structurally_complete\":{},\"decoder_integrity_verified\":{},",
        "\"geometry_from_reader\":{},\"sample_rate\":{},\"channels\":{},\"codec_start_ts\":{},\"codec_delay\":{},\"codec_padding\":{},\"codec_n_frames\":{},",
        "\"layout_diagnostic_available\":{},\"layout_site_code\":{},\"layout_page_bos\":{},\"layout_page_eos\":{},",
        "\"layout_serial_matches\":{},\"layout_page_end\":{},\"layout_declared_length\":{},",
        "\"tail_diagnostic_available\":{},\"tail_declared_bytes\":{},\"tail_read_bytes\":{},\"tail_read_code\":{},",
        "\"tail_content_code\":{},\"tail_eof_code\":{},\"envelope_profile_code\":{},\"source_span_length\":{},",
        "\"envelope_tail\":{},\"envelope_tail_verified\":{},\"source_eof_verified\":{}}}\n"),
        reason_code, origin_code, error_code, error_strict_code, d.available, d.strict_mode,
        d.witness_available, d.bound_request_present, d.bound_request_matches, d.proof_epoch_nonzero,
        d.witness_generation_matches, d.complete_for_request, d.decoder_error_code, d.decoder_strict_failure_code,
        d.witness_failure_code, number(d.bytes_verified), number(d.pages_verified), number(d.packets_returned), number(d.eos_granule),
        d.eos_observed, d.packet_queue_drained, d.prefix_verified, d.structurally_complete, d.decoder_integrity_verified,
        d.geometry_from_reader, number(d.sample_rate.map(u64::from)), number(d.channels.map(u64::from)), number(d.codec_start_ts),
        number(d.codec_delay.map(u64::from)), number(d.codec_padding.map(u64::from)), number(d.codec_n_frames),
        d.layout_diagnostic_available, number(d.layout_site_code.map(u64::from)), flag(d.layout_page_bos), flag(d.layout_page_eos),
        flag(d.layout_serial_matches), number(d.layout_page_end), number(d.layout_declared_length),
        d.tail_diagnostic_available, number(d.tail_declared_bytes.map(u64::from)), number(d.tail_read_bytes.map(u64::from)),
        number(d.tail_read_code.map(u64::from)), number(d.tail_content_code.map(u64::from)), number(d.tail_eof_code.map(u64::from)),
        d.envelope_profile_code, number(d.source_span_length), number(d.envelope_tail.map(u64::from)),
        d.envelope_tail_verified, d.source_eof_verified)
}

// Selection is tied to the actual remote loader variant, key and original source geometry.
fn native_spotify_envelope_scope(is_streaming: bool, key_present: bool,
    is_ogg_vorbis: bool, offset: u64, declared_length: u64) -> bool {
    is_streaming && key_present && is_ogg_vorbis
        && offset == SPOTIFY_OGG_HEADER_END && declared_length > SPOTIFY_OGG_HEADER_END
}

/// Bounded generated-only decoder input; installation is guarded in both native layers.
pub enum FixtureDecoderStep {
    Samples(Vec<f64>),
    ReadFailure,
    DecodeFailure,
    InvalidPacket,
    Exhausted,
}

fn fixture_decoder_host_guard() -> bool {
    if !cfg!(target_os = "linux") { return false; }
    let Ok(kernel) = std::fs::read_to_string("/proc/sys/kernel/osrelease") else { return false; };
    if !kernel.split('.').next().and_then(|s|s.parse::<u32>().ok()).is_some_and(|v|v>=5) {return false;}
    let Ok(cpu)=std::fs::read_to_string("/proc/cpuinfo") else {return false;};
    if !(cpu.contains("GenuineIntel") || cpu.contains("AuthenticAMD") || cpu.lines().any(|l|l.split_once(':').is_some_and(|(k,v)|k.trim()=="CPU architecture"&&v.trim()=="8"))) {return false;}
    let Ok(status)=std::fs::read_to_string("/proc/self/status") else {return false;};
    let field=|key:&str|status.lines().find_map(|l|l.split_once(':').and_then(|(k,v)|(k==key).then_some(v.trim())));
    if field("CapEff").and_then(|v|u64::from_str_radix(v,16).ok())!=Some(0) || field("NoNewPrivs")!=Some("1") {return false;}
    let Ok(entries)=std::fs::read_dir("/sys/class/net") else {return false;};
    let Ok(entries)=entries.collect::<std::io::Result<Vec<_>>>() else {return false;};
    entries.len()==1 && entries[0].file_name()=="lo"
}

fn fixture_strict_decoder(bytes:Vec<u8>,logical_length:u64)->Result<SymphoniaDecoder,()> {
    fixture_strict_decoder_source(bytes,logical_length,None)
}

/// Synthetic source throttling, accepted only through the guarded offline fixture.
#[derive(Clone, Default)]
pub struct FixtureSeekSource {
    token: LoadCancellation,
    delay_ms: Arc<AtomicUsize>,
    reads: Arc<AtomicUsize>,
}
impl FixtureSeekSource {
    pub fn throttle(&self, delay_ms: usize) {self.delay_ms.store(delay_ms,Ordering::SeqCst);}
    pub fn reads(&self)->usize {self.reads.load(Ordering::SeqCst)}
    pub fn cancelled(&self)->bool {self.token.is_cancelled()}
}
struct FixtureSeekMedia {
    source: Subfile<io::Cursor<Vec<u8>>>,
    control: FixtureSeekSource,
}
impl Read for FixtureSeekMedia {
    fn read(&mut self,out:&mut [u8])->io::Result<usize> {
        self.control.reads.fetch_add(1,Ordering::SeqCst);
        let started=Instant::now();
        loop {
            if self.control.token.is_cancelled() {
                return Err(io::Error::from(io::ErrorKind::ConnectionAborted));
            }
            if started.elapsed()>=Duration::from_millis(self.control.delay_ms.load(Ordering::SeqCst) as u64) {break;}
            thread::sleep(Duration::from_millis(5));
        }
        let length=if self.control.delay_ms.load(Ordering::SeqCst)>0 {out.len().min(1024)}else{out.len()};
        let bytes=self.source.read(&mut out[..length])?;
        self.control.token.record_read(bytes);
        Ok(bytes)
    }
}
impl Seek for FixtureSeekMedia {
    fn seek(&mut self,pos:SeekFrom)->io::Result<u64> {self.source.seek(pos)}
}
impl MediaSource for FixtureSeekMedia {
    fn is_seekable(&self)->bool {true}
    fn byte_len(&self)->Option<u64> {self.source.byte_len()}
}
fn fixture_strict_decoder_source(bytes:Vec<u8>,logical_length:u64,control:Option<FixtureSeekSource>)->Result<SymphoniaDecoder,()> {
    // Synthetic prefix exercises the same logical Ogg span as the remote Spotify loader.
    let physical_length=logical_length.checked_add(SPOTIFY_OGG_HEADER_END).ok_or(())?;
    let mut physical=vec![0u8;SPOTIFY_OGG_HEADER_END as usize];
    physical.extend_from_slice(&bytes);
    let source=Subfile::new(io::Cursor::new(physical),SPOTIFY_OGG_HEADER_END,physical_length).map_err(|_|())?;
    match control {
        Some(control)=>SymphoniaDecoder::new_strict(FixtureSeekMedia {source,control}).map_err(|_|()),
        None=>SymphoniaDecoder::new_strict(source).map_err(|_|()),
    }
}

fn fixture_script_valid(steps:&[FixtureDecoderStep]) -> bool {
    if steps.is_empty() || steps.len()>32 {return false;}
    let mut count=0usize;
    for (index,step) in steps.iter().enumerate() {
        match step {
            FixtureDecoderStep::Samples(samples) => {
                if samples.is_empty() || samples.len()>8192 || samples.len()%2!=0 || !samples.iter().all(|s|s.is_finite()) {return false;}
                let Some(total)=count.checked_add(samples.len()) else {return false;};count=total;
                if count>32768 {return false;}
            }
            _ if index+1!=steps.len()=>return false,
            _=>{}
        }
    }
    !matches!(steps.last(),Some(FixtureDecoderStep::Samples(_)))
}

struct FixtureDecoder {
    steps: std::collections::VecDeque<FixtureDecoderStep>,
    frames:u64,
}
impl AudioDecoder for FixtureDecoder {
    fn bind_play_request(&mut self,_:u64,position_ms:u32)->Result<u32,DecoderError> {Ok(position_ms)}
    fn seek(&mut self,_:u32)->Result<u32,DecoderError> {Err(DecoderError::FixtureRead)}
    fn next_packet(&mut self)->Result<Option<(AudioPacketPosition,AudioPacket<'static>)>,DecoderError> {
        match self.steps.pop_front().ok_or(DecoderError::FixtureRead)? {
            FixtureDecoderStep::Samples(samples)=>{
                let position=AudioPacketPosition {position_ms:(self.frames*1000/44100) as u32,skipped:false};
                self.frames+=samples.len() as u64/2;
                Ok(Some((position,AudioPacket::Samples(samples))))
            }
            FixtureDecoderStep::ReadFailure=>Err(DecoderError::FixtureRead),
            FixtureDecoderStep::DecodeFailure=>Err(DecoderError::MalformedPacket),
            FixtureDecoderStep::InvalidPacket=>Ok(Some((AudioPacketPosition {position_ms:0,skipped:false},AudioPacket::Raw(vec![1,2])))),
            FixtureDecoderStep::Exhausted=>Ok(None),
        }
    }
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    TrackTerminated {
        play_request_id:u64,
        track_id:SpotifyUri,
        reason:TerminalReason,
        sink_stopped:bool,
        structural_evidence:Option<DecoderStructuralEvidence>,
    },
    // Play request id changed
    PlayRequestIdChanged {
        play_request_id: u64,
    },
    // Fired when the player is stopped (e.g. by issuing a "stop" command to the player).
    Stopped {
        play_request_id: u64,
        track_id: SpotifyUri,
    },
    // The player is delayed by loading a track.
    Loading {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    // The player is preloading a track.
    Preloading {
        track_id: SpotifyUri,
    },
    // The player is playing a track.
    // This event is issued at the start of playback of whenever the position must be communicated
    // because it is out of sync. This includes:
    // start of a track
    // un-pausing
    // after a seek
    // after a buffer-underrun
    Playing {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    // The player entered a paused state.
    Paused {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    // The player thinks it's a good idea to issue a preload command for the next track now.
    // This event is intended for use within spirc.
    TimeToPreloadNextTrack {
        play_request_id: u64,
        track_id: SpotifyUri,
    },
    // The player reached the end of a track.
    // This event is intended for use within spirc. Spirc will respond by issuing another command.
    EndOfTrack {
        play_request_id: u64,
        track_id: SpotifyUri,
    },
    // The player was unable to load the requested track.
    Unavailable {
        play_request_id: u64,
        track_id: SpotifyUri,
    },
    // Spotify refused the key required to decrypt the requested track.
    AudioKeyUnavailable {
        play_request_id: u64,
        track_id: SpotifyUri,
    },
    // The mixer volume was set to a new level.
    VolumeChanged {
        volume: u16,
    },
    PositionCorrection {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    /// Requires `PlayerConfig::position_update_interval` to be set to Some.
    /// Once set this event will be sent periodically while playing the track to inform about the
    /// current playback position
    PositionChanged {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    Seeked {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    TrackChanged {
        audio_item: Box<AudioItem>,
    },
    SessionConnected {
        connection_id: String,
        user_name: String,
    },
    SessionDisconnected {
        connection_id: String,
        user_name: String,
    },
    SessionClientChanged {
        client_id: String,
        client_name: String,
        client_brand_name: String,
        client_model_name: String,
    },
    ShuffleChanged {
        shuffle: bool,
    },
    RepeatChanged {
        context: bool,
        track: bool,
    },
    AutoPlayChanged {
        auto_play: bool,
    },
    FilterExplicitContentChanged {
        filter: bool,
    },
}

impl PlayerEvent {
    pub fn get_play_request_id(&self) -> Option<u64> {
        use PlayerEvent::*;
        match self {
            TrackTerminated {play_request_id,..}
            | Loading {
                play_request_id, ..
            }
            | Unavailable {
                play_request_id, ..
            }
            | AudioKeyUnavailable {
                play_request_id, ..
            }
            | Playing {
                play_request_id, ..
            }
            | TimeToPreloadNextTrack {
                play_request_id, ..
            }
            | EndOfTrack {
                play_request_id, ..
            }
            | Paused {
                play_request_id, ..
            }
            | Stopped {
                play_request_id, ..
            }
            | PositionCorrection {
                play_request_id, ..
            }
            | Seeked {
                play_request_id, ..
            } => Some(*play_request_id),
            _ => None,
        }
    }
}

pub type PlayerEventChannel = mpsc::UnboundedReceiver<PlayerEvent>;

#[inline]
pub fn db_to_ratio(db: f64) -> f64 {
    f64::powf(10.0, db / DB_VOLTAGE_RATIO)
}

#[inline]
pub fn ratio_to_db(ratio: f64) -> f64 {
    ratio.log10() * DB_VOLTAGE_RATIO
}

pub fn duration_to_coefficient(duration: Duration) -> f64 {
    f64::exp(-1.0 / (duration.as_secs_f64() * SAMPLES_PER_SECOND as f64))
}

pub fn coefficient_to_duration(coefficient: f64) -> Duration {
    Duration::from_secs_f64(-1.0 / f64::ln(coefficient) / SAMPLES_PER_SECOND as f64)
}

#[derive(Clone, Copy, Debug)]
pub struct NormalisationData {
    // Spotify provides these as `f32`, but audio metadata can contain up to `f64`.
    // Also, this negates the need for casting during sample processing.
    pub track_gain_db: f64,
    pub track_peak: f64,
    pub album_gain_db: f64,
    pub album_peak: f64,
}

impl Default for NormalisationData {
    fn default() -> Self {
        Self {
            track_gain_db: 0.0,
            track_peak: 1.0,
            album_gain_db: 0.0,
            album_peak: 1.0,
        }
    }
}

impl NormalisationData {
    fn parse_from_ogg<T: Read + Seek>(mut file: T) -> io::Result<NormalisationData> {
        const SPOTIFY_NORMALIZATION_HEADER_START_OFFSET: u64 = 144;
        const NORMALISATION_DATA_SIZE: usize = 16;

        let newpos = file.seek(SeekFrom::Start(SPOTIFY_NORMALIZATION_HEADER_START_OFFSET))?;
        if newpos != SPOTIFY_NORMALIZATION_HEADER_START_OFFSET {
            error!(
                "NormalisationData::parse_from_file seeking to {SPOTIFY_NORMALIZATION_HEADER_START_OFFSET} but position is now {newpos}"
            );

            error!("Falling back to default (non-track and non-album) normalisation data.");

            return Ok(NormalisationData::default());
        }

        let mut buf = [0u8; NORMALISATION_DATA_SIZE];

        file.read_exact(&mut buf)?;

        let track_gain_db = f32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as f64;
        let track_peak = f32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as f64;
        let album_gain_db = f32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as f64;
        let album_peak = f32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]) as f64;

        Ok(Self {
            track_gain_db,
            track_peak,
            album_gain_db,
            album_peak,
        })
    }

    fn get_factor(config: &PlayerConfig, data: NormalisationData) -> f64 {
        if !config.normalisation {
            return 1.0;
        }

        let (gain_db, gain_peak) = if config.normalisation_type == NormalisationType::Album {
            (data.album_gain_db, data.album_peak)
        } else {
            (data.track_gain_db, data.track_peak)
        };

        // As per the ReplayGain 1.0 & 2.0 (proposed) spec:
        // https://wiki.hydrogenaud.io/index.php?title=ReplayGain_1.0_specification#Clipping_prevention
        // https://wiki.hydrogenaud.io/index.php?title=ReplayGain_2.0_specification#Clipping_prevention
        let normalisation_factor = if config.normalisation_method == NormalisationMethod::Basic {
            // For Basic Normalisation, factor = min(ratio of (ReplayGain + PreGain), 1.0 / peak level).
            // https://wiki.hydrogenaud.io/index.php?title=ReplayGain_1.0_specification#Peak_amplitude
            // https://wiki.hydrogenaud.io/index.php?title=ReplayGain_2.0_specification#Peak_amplitude
            // We then limit that to 1.0 as not to exceed dBFS (0.0 dB).
            let factor = f64::min(
                db_to_ratio(gain_db + config.normalisation_pregain_db),
                PCM_AT_0DBFS / gain_peak,
            );

            if factor > PCM_AT_0DBFS {
                info!(
                    "Lowering gain by {:.2} dB for the duration of this track to avoid potentially exceeding dBFS.",
                    ratio_to_db(factor)
                );

                PCM_AT_0DBFS
            } else {
                factor
            }
        } else {
            // For Dynamic Normalisation it's up to the player to decide,
            // factor = ratio of (ReplayGain + PreGain).
            // We then let the dynamic limiter handle gain reduction.
            let factor = db_to_ratio(gain_db + config.normalisation_pregain_db);
            let threshold_ratio = db_to_ratio(config.normalisation_threshold_dbfs);

            if factor > PCM_AT_0DBFS {
                let factor_db = gain_db + config.normalisation_pregain_db;
                let limiting_db = factor_db + config.normalisation_threshold_dbfs.abs();

                warn!(
                    "This track may exceed dBFS by {factor_db:.2} dB and be subject to {limiting_db:.2} dB of dynamic limiting at its peak."
                );
            } else if factor > threshold_ratio {
                let limiting_db = gain_db
                    + config.normalisation_pregain_db
                    + config.normalisation_threshold_dbfs.abs();

                info!(
                    "This track may be subject to {limiting_db:.2} dB of dynamic limiting at its peak."
                );
            }

            factor
        };

        debug!("Normalisation Data: {data:?}");
        debug!(
            "Calculated Normalisation Factor for {:?}: {:.2}%",
            config.normalisation_type,
            normalisation_factor * 100.0
        );

        normalisation_factor
    }
}

impl Player {
    pub fn new<F>(
        config: PlayerConfig,
        session: Session,
        volume_getter: Box<dyn VolumeGetter + Send>,
        sink_builder: F,
    ) -> io::Result<Arc<Self>>
    where
        F: FnOnce() -> Box<dyn Sink> + Send + 'static,
    {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let load_cancellations = Arc::new(LoadCancellations::default());
        let native_cancellations = load_cancellations.clone();

        if config.normalisation {
            debug!("Normalisation Type: {:?}", config.normalisation_type);
            debug!(
                "Normalisation Pregain: {:.1} dB",
                config.normalisation_pregain_db
            );
            debug!(
                "Normalisation Threshold: {:.1} dBFS",
                config.normalisation_threshold_dbfs
            );
            debug!("Normalisation Method: {:?}", config.normalisation_method);

            if config.normalisation_method == NormalisationMethod::Dynamic {
                // as_millis() has rounding errors (truncates)
                debug!(
                    "Normalisation Attack: {:.0} ms",
                    coefficient_to_duration(config.normalisation_attack_cf).as_secs_f64() * 1000.
                );
                debug!(
                    "Normalisation Release: {:.0} ms",
                    coefficient_to_duration(config.normalisation_release_cf).as_secs_f64() * 1000.
                );
                debug!("Normalisation Knee: {} dB", config.normalisation_knee_db);
            }
        }

        // The service drives I/O and timers throughout playback. Only the
        // blocking decoder loop needs a dedicated thread, not a worker pool.
        let runtime = tokio::runtime::Handle::try_current().map_err(io::Error::other)?;
        let handle = thread::Builder::new().name("disc-decoder".into()).spawn(move || {
            let player_id = PLAYER_COUNTER.fetch_add(1, Ordering::AcqRel);
            debug!("new Player [{player_id}]");

            let converter = Converter::new(config.ditherer);
            let normalisation_knee_factor = 1.0 / (8.0 * config.normalisation_knee_db);

            // TODO: it would be neat if we could watch for added or modified files in the
            // specified directories, and dynamically update the lookup. Currently, a new player
            // must be created for any new local files to be playable.
            let local_file_lookup =
                create_local_file_lookup(config.local_file_directories.as_slice());

            let internal = PlayerInternal {
                session,
                config,
                commands: cmd_rx,
                load_handles: Arc::new(Mutex::new(HashMap::new())),
                load_cancellations: native_cancellations,

                state: PlayerState::Stopped,
                preload: PlayerPreload::None,
                sink: sink_builder(),
                sink_status: SinkStatus::Closed,
                seeked_request: None,
                sink_event_callback: None,
                event_callback: None,
                volume_getter,
                event_senders: vec![],
                converter,

                normalisation_peaks: [0.0; 2],
                normalisation_integrators: [0.0; 2],
                normalisation_channel: 0,
                normalisation_knee_factor,

                auto_normalise_as_album: false,

                player_id,
                play_request_id_generator: SeqGenerator::new(1),
                last_progress_update: Instant::now(),

                local_file_lookup: Arc::new(local_file_lookup),
            };

            // While PlayerInternal is written as a future, it still contains blocking code.
            // It must be run by using block_on() in a dedicated thread.
            runtime.block_on(internal);

            debug!("PlayerInternal thread finished.");
        })?;

        Ok(Arc::new(Self {
            commands: Some(cmd_tx),
            thread_handle: Some(handle),
            load_cancellations,
        }))
    }

    /// Disconnect the sole owner and let the caller observe actual thread exit.
    /// Drop still cancels loads and closes the command channel before returning.
    pub fn into_shutdown_handle(mut self) -> Option<thread::JoinHandle<()>> {
        self.thread_handle.take()
    }

    pub fn is_invalid(&self) -> bool {
        if let Some(handle) = self.thread_handle.as_ref() {
            return handle.is_finished();
        }
        true
    }

    fn command(&self, cmd: PlayerCommand) {
        if let Some(commands) = self.commands.as_ref() {
            if let Err(e) = commands.send(cmd) {
                error!("Player Commands Error: {e}");
            }
        }
    }

    pub fn load(&self, track_id: SpotifyUri, start_playing: bool, position_ms: u32) {
        let cancellation = LoadCancellation::new();
        self.load_cancellations.register(&cancellation);
        self.command(PlayerCommand::Load {
            cancellation,
            prepared: None,
            track_id,
            play: start_playing,
            position_ms,
        });
    }

    /// Load the exact metadata-listed Ogg asset whose key the native preflight accepted.
    /// The item keeps the actual source identity, including a provider-declared
    /// relink. No identifiers or key enter diagnostics.
    pub fn load_prepared(&self, prepared: PreparedAudio) {
        self.load_prepared_at(prepared,true,0);
    }
    pub fn load_prepared_at(&self,prepared:PreparedAudio,play:bool,position_ms:u32) {
        let cancellation = prepared.spool.as_ref().map(|s| s.cancellation.clone()).unwrap_or_default();
        self.load_cancellations.register(&cancellation);
        self.command(PlayerCommand::Load {
            cancellation, track_id: prepared.item.track_id.clone(),
            prepared: Some(prepared), play, position_ms,
        });
    }

    pub fn preload(&self, track_id: SpotifyUri) {
        self.command(PlayerCommand::Preload { track_id });
    }

    pub fn play(&self) {
        self.command(PlayerCommand::Play)
    }

    pub fn pause(&self) {
        self.command(PlayerCommand::Pause)
    }

    pub fn stop(&self) {
        // Decoder reads can block the native command loop. Wake them before enqueueing Stop.
        self.load_cancellations.cancel_all();
        self.command(PlayerCommand::Stop)
    }

    /// The command and synchronous Sink::stop completed, not a speaker route.
    pub fn stop_with_completion(&self) -> oneshot::Receiver<Result<(), ()>> {
        self.load_cancellations.cancel_all();
        let (tx, rx) = oneshot::channel();
        self.command(PlayerCommand::StopWithCompletion(tx));
        rx
    }

    /// Generated fixture only; the private adapter enforces its Linux host guard.
    pub fn fixture_sink_packet(&self, samples: Vec<f64>) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        self.command(PlayerCommand::FixtureSinkPacket(samples, tx));
        rx
    }

    /// Installs a finite generated decoder through the actual Player poll loop.
    pub fn fixture_decoder(&self,item:AudioItem,steps:Vec<FixtureDecoderStep>) -> oneshot::Receiver<Result<(),()>> {
        let (tx,rx)=oneshot::channel();
        if !fixture_decoder_host_guard() || !fixture_script_valid(&steps) {let _=tx.send(Err(()));return rx;}
        self.command(PlayerCommand::FixtureDecoder(item,steps,tx));
        rx
    }

    /// Generated decoder replacement only; Load identity/reuse follows production code.
    pub fn fixture_reuse_decoder(&self,steps:Vec<FixtureDecoderStep>) -> oneshot::Receiver<Result<(),()>> {
        let (tx,rx)=oneshot::channel();
        if !fixture_decoder_host_guard() || !fixture_script_valid(&steps) {let _=tx.send(Err(()));return rx;}
        self.command(PlayerCommand::FixtureReuseDecoder(steps,tx));rx
    }

    /// Encoded synthetic input only; the actual strict reader and Vorbis decoder own all proof.
    pub fn fixture_strict_ogg(&self,item:AudioItem,bytes:Vec<u8>,declared_len:u64)->oneshot::Receiver<Result<(),()>> {
        self.fixture_strict_ogg_position(item,bytes,declared_len,0)
    }

    pub fn fixture_strict_ogg_position(&self,item:AudioItem,bytes:Vec<u8>,declared_len:u64,position_ms:u32)->oneshot::Receiver<Result<(),()>> {
        self.fixture_strict_ogg_restore(item,bytes,declared_len,position_ms,false)
    }
    pub fn fixture_strict_ogg_restore(&self,item:AudioItem,bytes:Vec<u8>,declared_len:u64,position_ms:u32,paused:bool)->oneshot::Receiver<Result<(),()>> {
        let (tx,rx)=oneshot::channel();
        if !fixture_decoder_host_guard() || bytes.is_empty() || bytes.len()>4*1024*1024 || declared_len==0 || declared_len>4*1024*1024 {
            let _=tx.send(Err(()));return rx;
        }
        self.command(PlayerCommand::FixtureStrictOgg(item,bytes,declared_len,position_ms,paused,None,tx));rx
    }

    pub fn fixture_reuse_strict_ogg(&self,bytes:Vec<u8>,declared_len:u64)->oneshot::Receiver<Result<(),()>> {
        let (tx,rx)=oneshot::channel();
        if !fixture_decoder_host_guard() || bytes.is_empty() || bytes.len()>4*1024*1024 || declared_len==0 || declared_len>4*1024*1024 {
            let _=tx.send(Err(()));return rx;
        }
        self.command(PlayerCommand::FixtureReuseStrictOgg(bytes,declared_len,tx));rx
    }

    pub fn seek(&self, position_ms: u32) {
        self.command(PlayerCommand::Seek(position_ms));
    }

    pub fn fixture_strict_ogg_controlled(&self,item:AudioItem,bytes:Vec<u8>,declared_len:u64,
        position_ms:u32,paused:bool,source:FixtureSeekSource)->oneshot::Receiver<Result<(),()>> {
        let (tx,rx)=oneshot::channel();
        if !fixture_decoder_host_guard() {let _=tx.send(Err(()));return rx;}
        self.command(PlayerCommand::FixtureStrictOgg(item,bytes,declared_len,position_ms,paused,Some(source),tx));
        rx
    }

    /// Source-consumption heartbeat for the resident seek watchdog.
    pub fn seek_read_progress(&self) -> Option<u32> {
        self.load_cancellations.current.lock().ok()?.as_ref()?
            .upgrade().map(|token| token.read_progress())
    }

    pub fn set_session(&self, session: Session) {
        self.command(PlayerCommand::SetSession(session));
    }

    pub fn get_player_event_channel(&self) -> PlayerEventChannel {
        let (event_sender, event_receiver) = mpsc::unbounded_channel();
        self.command(PlayerCommand::AddEventSender(event_sender));
        event_receiver
    }

    pub async fn await_end_of_track(&self) {
        let mut channel = self.get_player_event_channel();
        while let Some(event) = channel.recv().await {
            if matches!(
                event,
                PlayerEvent::EndOfTrack { .. } | PlayerEvent::TrackTerminated { .. } | PlayerEvent::Stopped { .. }
            ) {
                return;
            }
        }
    }

    pub fn set_sink_event_callback(&self, callback: Option<SinkEventCallback>) {
        self.command(PlayerCommand::SetSinkEventCallback(callback));
    }

    pub fn set_event_callback(&self, callback: Option<PlayerEventCallback>) {
        self.command(PlayerCommand::SetEventCallback(callback));
    }

    pub fn emit_volume_changed_event(&self, volume: u16) {
        self.command(PlayerCommand::EmitVolumeChangedEvent(volume));
    }

    pub fn set_auto_normalise_as_album(&self, setting: bool) {
        self.command(PlayerCommand::SetAutoNormaliseAsAlbum(setting));
    }

    pub fn emit_filter_explicit_content_changed_event(&self, filter: bool) {
        self.command(PlayerCommand::EmitFilterExplicitContentChangedEvent(filter));
    }

    pub fn emit_session_connected_event(&self, connection_id: String, user_name: String) {
        self.command(PlayerCommand::EmitSessionConnectedEvent {
            connection_id,
            user_name,
        });
    }

    pub fn emit_session_disconnected_event(&self, connection_id: String, user_name: String) {
        self.command(PlayerCommand::EmitSessionDisconnectedEvent {
            connection_id,
            user_name,
        });
    }

    pub fn emit_session_client_changed_event(
        &self,
        client_id: String,
        client_name: String,
        client_brand_name: String,
        client_model_name: String,
    ) {
        self.command(PlayerCommand::EmitSessionClientChangedEvent {
            client_id,
            client_name,
            client_brand_name,
            client_model_name,
        });
    }

    pub fn emit_shuffle_changed_event(&self, shuffle: bool) {
        self.command(PlayerCommand::EmitShuffleChangedEvent(shuffle));
    }

    pub fn emit_repeat_changed_event(&self, context: bool, track: bool) {
        self.command(PlayerCommand::EmitRepeatChangedEvent { context, track });
    }

    pub fn emit_auto_play_changed_event(&self, auto_play: bool) {
        self.command(PlayerCommand::EmitAutoPlayChangedEvent(auto_play));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        debug!("Shutting down player thread ...");
        self.load_cancellations.cancel_all();
        self.commands = None;
        if let Some(handle) = self.thread_handle.take() {
            // Destruction can run on a current-thread service runtime after a
            // close deadline. Joining an unfinished decoder there stalls IPC.
            if handle.is_finished() || tokio::runtime::Handle::try_current().is_err() {
                if let Err(e)=handle.join() {error!("Player thread Error: {e:?}");}
            } else {
                let _=thread::Builder::new().name("librespot-reaper".into()).spawn(move||{
                    if let Err(e)=handle.join() {error!("Player thread Error: {e:?}");}
                });
            }
        }
    }
}

/// Native preflight result. No Debug implementation: contains an audio key.
pub struct PreparedAudio {
    pub requested: SpotifyUri,
    pub item: AudioItem,
    pub format: AudioFileFormat,
    pub file: crate::core::FileId,
    pub key: crate::core::audio_key::AudioKey,
    pub spool: Option<PreparedSpool>,
}

/// Owns the preflight fetch until it is transferred to the player's load token.
/// Dropping a cancelled preflight also cancels its fetch task and reservation.
pub struct PreparedSpool {
    file_id: crate::core::FileId,
    file: Option<AudioFile>,
    cancellation: LoadCancellation,
    transferred: bool,
}
impl PreparedSpool {
    pub async fn open(source: crate::audio::ResolvedAudioFile<'_>, rate: usize) -> Result<Self, Error> {
        let mut spool = Self { file_id: source.file_id(), file: None, cancellation: LoadCancellation::new(), transferred: false };
        spool.file = Some(source.open(rate, spool.cancellation.clone()).await?);
        Ok(spool)
    }
    fn take_for(mut self, expected: crate::core::FileId) -> Result<AudioFile, Error> {
        if self.file_id != expected {
            return Err(Error::failed_precondition("prepared spool identity mismatch"));
        }
        let file = self.file.take().ok_or_else(|| Error::failed_precondition("prepared spool missing file"))?;
        self.transferred = true;
        Ok(file)
    }
}
impl Drop for PreparedSpool {
    fn drop(&mut self) {
        if !self.transferred { self.cancellation.cancel(); }
    }
}

struct PlayerLoadedTrackData {
    decoder: Decoder,
    normalisation_data: NormalisationData,
    stream_loader_controller: StreamLoaderController,
    audio_item: AudioItem,
    bytes_per_second: usize,
    duration_ms: u32,
    stream_position_ms: u32,
    is_explicit: bool,
}

impl PlayerLoadedTrackData {
    // DISC replay prepares a fresh stream. A finished decoder would otherwise
    // pin the previous tmpfs reader until a later Stop or Load. Close its own
    // fetch only, leaving any concurrently prepared successor alone.
    fn into_reusable(self) -> Option<Self> {
        if self.stream_loader_controller.load_cancellation().is_some() {
            self.stream_loader_controller.close();
            None
        } else {
            Some(self)
        }
    }
}

// Opt-in failure-boundary diagnostics: fixed sites and numeric error categories only.
// Never format provider errors: their text may include URLs, track IDs or account data.
#[derive(Clone, Copy)]
enum PlaybackFailureSite {
    Metadata, Availability, Format, MediaOpen, StreamController, Subfile,
    DecoderOpen, DecoderSeek, RequestBind, SinkStart, SinkWrite, LoaderClosed, Terminal,
}
enum PlaybackFailureDetail<'a> {
    Unavailable, Core(&'a Error), Io(&'a io::Error), Decoder(&'a DecoderError),
    Sink, WorkerClosed, Terminal(TerminalReason),
}
fn playback_failure_line(site: PlaybackFailureSite, detail: PlaybackFailureDetail<'_>) -> String {
    let site = match site {
        PlaybackFailureSite::Metadata => "metadata",
        PlaybackFailureSite::Availability => "availability",
        PlaybackFailureSite::Format => "format",
        PlaybackFailureSite::MediaOpen => "media_open",
        PlaybackFailureSite::StreamController => "stream_controller",
        PlaybackFailureSite::Subfile => "subfile",
        PlaybackFailureSite::DecoderOpen => "decoder_open",
        PlaybackFailureSite::DecoderSeek => "decoder_seek",
        PlaybackFailureSite::RequestBind => "request_bind",
        PlaybackFailureSite::SinkStart => "sink_start",
        PlaybackFailureSite::SinkWrite => "sink_write",
        PlaybackFailureSite::LoaderClosed => "loader_closed",
        PlaybackFailureSite::Terminal => "terminal",
    };
    let (category, code, errno) = match detail {
        PlaybackFailureDetail::Unavailable => ("unavailable", 0, None),
        PlaybackFailureDetail::Core(error) => ("core", error.kind as i32,
            error.error.downcast_ref::<io::Error>().and_then(io::Error::raw_os_error)),
        PlaybackFailureDetail::Io(error) => ("io", 0, error.raw_os_error()),
        PlaybackFailureDetail::Decoder(error) => ("decoder", i32::from(error.terminal_code()), None),
        PlaybackFailureDetail::Sink => ("sink", 0, None),
        PlaybackFailureDetail::WorkerClosed => ("worker_closed", 0, None),
        PlaybackFailureDetail::Terminal(reason) => ("terminal", match reason {
            TerminalReason::DecoderExhausted => 1, TerminalReason::ReadFailure => 2,
            TerminalReason::DecodeFailure => 3, TerminalReason::SampleFailure => 4,
            TerminalReason::ExplicitSkip => 5, TerminalReason::SinkFailure => 6,
            TerminalReason::SinkStopFailure => 7,
        }, None),
    };
    let errno = errno.map_or_else(|| "null".to_owned(), |n| n.to_string());
    let event = if site == "terminal" && category == "terminal" && matches!(code, 1 | 5) {
        "disc_playback_end_v1"
    } else { "disc_playback_failure_v1" };
    format!("{{\"event\":\"{event}\",\"site\":\"{site}\",\"category\":\"{category}\",\"code\":{code},\"io_errno\":{errno}}}\n")
}
fn playback_failure_diagnostic(site: PlaybackFailureSite, detail: PlaybackFailureDetail<'_>) {
    if std::env::var_os("DISC_PLAYBACK_DIAGNOSTIC").as_deref() != Some(std::ffi::OsStr::new("1")) { return; }
    let line = playback_failure_line(site, detail);
    if line.len() <= 256 {
        // Best-effort publication, matching the existing terminal diagnostic boundary.
        librespot_core::disc_eprintln!("{}",line.trim_end_matches('\n'));
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LoadError {
    Unavailable,
    AudioKeyUnavailable,
    Cancelled,
}

impl LoadError {
    fn after_decoder_failure(audio_key_unavailable: bool) -> Self {
        if audio_key_unavailable {
            Self::AudioKeyUnavailable
        } else {
            Self::Unavailable
        }
    }
}

enum PlayerPreload {
    None,
    Loading {
        track_id: SpotifyUri,
        loader: Pin<Box<dyn FusedFuture<Output = Result<PlayerLoadedTrackData, LoadError>> + Send>>,
    },
    Ready {
        track_id: SpotifyUri,
        loaded_track: Box<PlayerLoadedTrackData>,
    },
}

type Decoder = Box<dyn AudioDecoder + Send>;

enum PlayerState {
    Stopped,
    Loading {
        track_id: SpotifyUri,
        play_request_id: u64,
        start_playback: bool,
        loader: Pin<Box<dyn FusedFuture<Output = Result<PlayerLoadedTrackData, LoadError>> + Send>>,
    },
    Paused {
        track_id: SpotifyUri,
        play_request_id: u64,
        decoder: Decoder,
        audio_item: AudioItem,
        normalisation_data: NormalisationData,
        normalisation_factor: f64,
        stream_loader_controller: StreamLoaderController,
        bytes_per_second: usize,
        duration_ms: u32,
        stream_position_ms: u32,
        suggested_to_preload_next_track: bool,
        is_explicit: bool,
    },
    Playing {
        track_id: SpotifyUri,
        play_request_id: u64,
        decoder: Decoder,
        normalisation_data: NormalisationData,
        audio_item: AudioItem,
        normalisation_factor: f64,
        stream_loader_controller: StreamLoaderController,
        bytes_per_second: usize,
        duration_ms: u32,
        stream_position_ms: u32,
        reported_nominal_start_time: Option<Instant>,
        suggested_to_preload_next_track: bool,
        is_explicit: bool,
    },
    EndOfTrack {
        track_id: SpotifyUri,
        play_request_id: u64,
        // Preserve the request identity for a late Stop even after release.
        loaded_track: Option<PlayerLoadedTrackData>,
    },
    Invalid,
}

impl PlayerState {
    fn is_playing(&self) -> bool {
        use self::PlayerState::*;
        match *self {
            Stopped | EndOfTrack { .. } | Paused { .. } | Loading { .. } => false,
            Playing { .. } => true,
            Invalid => {
                error!("PlayerState::is_playing in invalid state");
                exit(1);
            }
        }
    }

    #[allow(dead_code)]
    fn is_stopped(&self) -> bool {
        use self::PlayerState::*;
        matches!(self, Stopped)
    }

    #[allow(dead_code)]
    fn is_loading(&self) -> bool {
        use self::PlayerState::*;
        matches!(self, Loading { .. })
    }

    fn decoder(&mut self) -> Option<&mut Decoder> {
        use self::PlayerState::*;
        match *self {
            Stopped | EndOfTrack { .. } | Loading { .. } => None,
            Paused {
                ref mut decoder, ..
            }
            | Playing {
                ref mut decoder, ..
            } => Some(decoder),
            Invalid => {
                error!("PlayerState::decoder in invalid state");
                exit(1);
            }
        }
    }

    fn playing_to_end_of_track(&mut self) {
        use self::PlayerState::*;
        let new_state = mem::replace(self, Invalid);
        match new_state {
            Playing {
                track_id,
                play_request_id,
                decoder,
                duration_ms,
                bytes_per_second,
                normalisation_data,
                stream_loader_controller,
                stream_position_ms,
                is_explicit,
                audio_item,
                ..
            } => {
                *self = EndOfTrack {
                    track_id,
                    play_request_id,
                    loaded_track: PlayerLoadedTrackData {
                        decoder,
                        normalisation_data,
                        stream_loader_controller,
                        audio_item,
                        bytes_per_second,
                        duration_ms,
                        stream_position_ms,
                        is_explicit,
                    }.into_reusable(),
                };
            }
            _ => {
                error!("Called playing_to_end_of_track in non-playing state: {new_state:?}");
                exit(1);
            }
        }
    }

    fn paused_to_playing(&mut self) {
        use self::PlayerState::*;
        let new_state = mem::replace(self, Invalid);
        match new_state {
            Paused {
                track_id,
                play_request_id,
                decoder,
                audio_item,
                normalisation_data,
                normalisation_factor,
                stream_loader_controller,
                duration_ms,
                bytes_per_second,
                stream_position_ms,
                suggested_to_preload_next_track,
                is_explicit,
            } => {
                *self = Playing {
                    track_id,
                    play_request_id,
                    decoder,
                    audio_item,
                    normalisation_data,
                    normalisation_factor,
                    stream_loader_controller,
                    duration_ms,
                    bytes_per_second,
                    stream_position_ms,
                    reported_nominal_start_time: Instant::now()
                        .checked_sub(Duration::from_millis(stream_position_ms as u64)),
                    suggested_to_preload_next_track,
                    is_explicit,
                };
            }
            _ => {
                error!("PlayerState::paused_to_playing in invalid state: {new_state:?}");
                exit(1);
            }
        }
    }

    fn playing_to_paused(&mut self) {
        use self::PlayerState::*;
        let new_state = mem::replace(self, Invalid);
        match new_state {
            Playing {
                track_id,
                play_request_id,
                decoder,
                audio_item,
                normalisation_data,
                normalisation_factor,
                stream_loader_controller,
                duration_ms,
                bytes_per_second,
                stream_position_ms,
                suggested_to_preload_next_track,
                is_explicit,
                ..
            } => {
                *self = Paused {
                    track_id,
                    play_request_id,
                    decoder,
                    audio_item,
                    normalisation_data,
                    normalisation_factor,
                    stream_loader_controller,
                    duration_ms,
                    bytes_per_second,
                    stream_position_ms,
                    suggested_to_preload_next_track,
                    is_explicit,
                };
            }
            _ => {
                error!("PlayerState::playing_to_paused in invalid state: {new_state:?}");
                exit(1);
            }
        }
    }
}

struct PlayerTrackLoader {
    session: Session,
    config: PlayerConfig,
    local_file_lookup: Arc<LocalFileLookup>,
    cancellation: LoadCancellation,
}

impl PlayerTrackLoader {
    // Strict binding must receive the original request, including out-of-range values.
    // Replacing it with zero would turn a refused suffix into a qualified full-prefix replay.
    fn initial_position_ms(position_ms:u32,duration_ms:u32,format:AudioFileFormat,passthrough:bool)->u32 {
        let strict_remote=AudioFiles::is_ogg_vorbis(format) && !(cfg!(feature="passthrough-decoder") && passthrough);
        if strict_remote || position_ms<=duration_ms {position_ms} else {0}
    }

    fn is_audio_key_unavailable(error: &Error) -> bool {
        matches!(
            error.error.downcast_ref::<AudioKeyError>(),
            Some(AudioKeyError::AesKey | AudioKeyError::Refused(_))
        )
    }

    async fn find_available_alternative(&self, audio_item: AudioItem) -> Option<AudioItem> {
        if let Err(e) = audio_item.availability {
            error!("Track is unavailable: {e}");
            None
        } else if !audio_item.files.is_empty() {
            Some(audio_item)
        } else if let Some(alternatives) = audio_item.alternatives {
            let Tracks(alternatives_vec) = alternatives; // required to make `into_iter` able to move

            let alternatives: FuturesUnordered<_> = alternatives_vec
                .into_iter()
                .map(|alt_id| AudioItem::get_file(&self.session, alt_id))
                .collect();

            alternatives
                .filter_map(|x| future::ready(x.ok()))
                .filter(|x| future::ready(x.availability.is_ok()))
                .next()
                .await
        } else {
            error!("Track should be available, but no alternatives found.");
            None
        }
    }

    fn stream_data_rate(&self, format: AudioFileFormat) -> Option<usize> {
        let kbps = match format {
            AudioFileFormat::OGG_VORBIS_96 => 12.,
            AudioFileFormat::OGG_VORBIS_160 => 20.,
            AudioFileFormat::OGG_VORBIS_320 => 40.,
            AudioFileFormat::MP3_256 => 32.,
            AudioFileFormat::MP3_320 => 40.,
            AudioFileFormat::MP3_160 => 20.,
            AudioFileFormat::MP3_96 => 12.,
            AudioFileFormat::MP3_160_ENC => 20.,
            AudioFileFormat::AAC_24 => 3.,
            AudioFileFormat::AAC_48 => 6.,
            AudioFileFormat::AAC_160 => 20.,
            AudioFileFormat::AAC_320 => 40.,
            AudioFileFormat::MP4_128 => 16.,
            AudioFileFormat::OTHER5 => 40.,
            AudioFileFormat::FLAC_FLAC => 112., // assume 900 kbit/s on average
            AudioFileFormat::XHE_AAC_12 => 1.5,
            AudioFileFormat::XHE_AAC_16 => 2.,
            AudioFileFormat::XHE_AAC_24 => 3.,
            AudioFileFormat::FLAC_FLAC_24BIT => 3.,
        };
        let data_rate: f32 = kbps * 1024.;
        Some(data_rate.ceil() as usize)
    }

    async fn load_track(
        &self,
        track_uri: SpotifyUri,
        position_ms: u32,
    ) -> Result<PlayerLoadedTrackData, LoadError> {
        match track_uri {
            SpotifyUri::Track { .. } | SpotifyUri::Episode { .. } => {
                self.load_remote_track(track_uri, position_ms).await
            }
            SpotifyUri::Local { .. } => self
                .load_local_track(track_uri, position_ms)
                .await
                .ok_or(LoadError::Unavailable),
            _ => {
                error!("Cannot handle load of track with URI: <{track_uri}>",);
                Err(LoadError::Unavailable)
            }
        }
    }

    async fn load_remote_track(
        &self,
        track_uri: SpotifyUri,
        position_ms: u32,
    ) -> Result<PlayerLoadedTrackData, LoadError> {
        let track_id: SpotifyId = match (&track_uri).try_into() {
            Ok(id) => id,
            Err(_) => {
                warn!("<{track_uri}> could not be converted to a base62 ID");
                return Err(LoadError::Unavailable);
            }
        };

        let audio_item = match AudioItem::get_file(&self.session, track_uri).await {
            Ok(audio) => match self.find_available_alternative(audio).await {
                Some(audio) => audio,
                None => {
                    playback_failure_diagnostic(PlaybackFailureSite::Availability, PlaybackFailureDetail::Unavailable);
                    warn!(
                        "spotify:track:<{}> is not available",
                        track_id.to_base62().unwrap_or_default()
                    );
                    return Err(LoadError::Unavailable);
                }
            },
            Err(e) => {
                playback_failure_diagnostic(PlaybackFailureSite::Metadata, PlaybackFailureDetail::Core(&e));
                error!("Unable to load audio item: {e:?}");
                return Err(LoadError::Unavailable);
            }
        };

        info!(
            "Loading <{}> with Spotify URI <{}>",
            audio_item.name, audio_item.uri
        );

        // (Most) podcasts seem to support only 96 kbps Ogg Vorbis, so fall back to it
        let formats = match self.config.bitrate {
            Bitrate::Bitrate96 => [
                AudioFileFormat::OGG_VORBIS_96,
                AudioFileFormat::MP3_96,
                AudioFileFormat::OGG_VORBIS_160,
                AudioFileFormat::MP3_160,
                AudioFileFormat::MP3_256,
                AudioFileFormat::OGG_VORBIS_320,
                AudioFileFormat::MP3_320,
            ],
            Bitrate::Bitrate160 => [
                AudioFileFormat::OGG_VORBIS_160,
                AudioFileFormat::MP3_160,
                AudioFileFormat::OGG_VORBIS_96,
                AudioFileFormat::MP3_96,
                AudioFileFormat::MP3_256,
                AudioFileFormat::OGG_VORBIS_320,
                AudioFileFormat::MP3_320,
            ],
            Bitrate::Bitrate320 => [
                AudioFileFormat::OGG_VORBIS_320,
                AudioFileFormat::MP3_320,
                AudioFileFormat::MP3_256,
                AudioFileFormat::OGG_VORBIS_160,
                AudioFileFormat::MP3_160,
                AudioFileFormat::OGG_VORBIS_96,
                AudioFileFormat::MP3_96,
            ],
        };

        let (format, file_id) =
            match formats
                .iter()
                .find_map(|format| match audio_item.files.get(format) {
                    Some(&file_id) => Some((*format, file_id)),
                    _ => None,
                }) {
                Some(t) => t,
                None => {
                    warn!(
                        "<{}> is not available in any supported format",
                        audio_item.name
                    );
                    playback_failure_diagnostic(PlaybackFailureSite::Format, PlaybackFailureDetail::Unavailable);
                    return Err(LoadError::Unavailable);
                }
            };

        self.load_remote_file(audio_item, format, file_id, None, None, position_ms).await
    }

    async fn load_remote_file(
        &self, audio_item: AudioItem, format: AudioFileFormat,
        file_id: crate::core::FileId, key: Option<crate::core::audio_key::AudioKey>, mut spool: Option<PreparedSpool>, position_ms: u32,
    ) -> Result<PlayerLoadedTrackData, LoadError> {
        let track_id = SpotifyId::try_from(&audio_item.track_id).map_err(|_| LoadError::Unavailable)?;
        let bytes_per_second = self
            .stream_data_rate(format)
            .ok_or(LoadError::Unavailable)?;

        // This is only a loop to be able to reload the file if an error occurred
        // while opening a cached file.
        loop {
            let encrypted_file = AudioFile::open_cancellable(
                &self.session,
                file_id,
                bytes_per_second,
                self.cancellation.clone(),
            );

            let opened = if let Some(prepared) = spool.take() {
                prepared.take_for(file_id)
            } else { encrypted_file.await };
            let encrypted_file = match opened {
                Ok(encrypted_file) => encrypted_file,
                Err(e) => {
                    playback_failure_diagnostic(PlaybackFailureSite::MediaOpen, PlaybackFailureDetail::Core(&e));
                    error!("Unable to load encrypted file: {e:?}");
                    return Err(LoadError::Unavailable);
                }
            };

            let is_cached = encrypted_file.is_cached();
            let is_streaming = matches!(&encrypted_file, AudioFile::Streaming(_));

            let stream_loader_controller = encrypted_file
                .get_stream_loader_controller()
                .map_err(|e| {
                    playback_failure_diagnostic(PlaybackFailureSite::StreamController, PlaybackFailureDetail::Core(&e));
                    LoadError::Unavailable
                })?;

            // Not all audio files are encrypted. If we can't get a key, try loading the track
            // without decryption. If the file was encrypted after all, the decoder will fail
            // parsing and bail out, so we should be safe from outputting ear-piercing noise.
            let (key, audio_key_unavailable) =
                match if let Some(key) = key { Ok(key) } else { self.session.audio_key().request(track_id, file_id).await } {
                    Ok(key) => (Some(key), false),
                    Err(e) => {
                        let unavailable = Self::is_audio_key_unavailable(&e);
                        warn!("Unable to load key, continuing without decryption: {e}");
                        (None, unavailable)
                    }
                };

            let key_present = key.is_some();
            let mut decrypted_file = AudioDecrypt::new(key, encrypted_file);

            let is_ogg_vorbis = AudioFiles::is_ogg_vorbis(format);
            let (offset, mut normalisation_data) = if is_ogg_vorbis {
                // Spotify stores normalisation data in a custom Ogg packet instead of Vorbis comments.
                let normalisation_data =
                    NormalisationData::parse_from_ogg(&mut decrypted_file).ok();
                (SPOTIFY_OGG_HEADER_END, normalisation_data)
            } else {
                (0, None)
            };

            let declared_length = stream_loader_controller.len() as u64;
            let native_envelope = native_spotify_envelope_scope(
                is_streaming, key_present, is_ogg_vorbis, offset, declared_length);
            let audio_file = match Subfile::new(
                decrypted_file,
                offset,
                declared_length,
            ) {
                Ok(audio_file) => audio_file,
                Err(e) => {
                    playback_failure_diagnostic(PlaybackFailureSite::Subfile, PlaybackFailureDetail::Io(&e));
                    error!("PlayerTrackLoader::load_track error opening subfile: {e}");
                    return Err(LoadError::Unavailable);
                }
            };

            let mut symphonia_decoder = |audio_file, format| {
                let decoded=if native_envelope {SymphoniaDecoder::new_native_spotify_stream(audio_file)}
                    else if is_ogg_vorbis {SymphoniaDecoder::new_strict(audio_file)}
                    else {SymphoniaDecoder::new(audio_file, format)};
                decoded.map(|mut decoder| {
                    // For formats other that Vorbis, we'll try getting normalisation data from
                    // ReplayGain metadata fields, if present.
                    if normalisation_data.is_none() {
                        normalisation_data = decoder.normalisation_data();
                    }
                    Box::new(decoder) as Decoder
                })
            };

            let mut hint = Hint::new();
            if let Some(mime_type) = AudioFiles::mime_type(format) {
                hint.mime_type(mime_type);
            }

            #[cfg(feature = "passthrough-decoder")]
            let decoder_type = if self.config.passthrough {
                PassthroughDecoder::new(audio_file, format).map(|x| Box::new(x) as Decoder)
            } else {
                symphonia_decoder(audio_file, hint)
            };

            #[cfg(not(feature = "passthrough-decoder"))]
            let decoder_type = { symphonia_decoder(audio_file, hint) };

            let normalisation_data = normalisation_data.unwrap_or_else(|| {
                warn!("Unable to get normalisation data, continuing with defaults.");
                NormalisationData::default()
            });

            let mut decoder = match decoder_type {
                Ok(decoder) => decoder,
                Err(e) if is_cached => {
                    warn!("Unable to read cached audio file: {e}. Trying to download it.");

                    match self.session.cache() {
                        Some(cache) => {
                            if cache.remove_file(file_id).is_err() {
                                error!("Error removing file from cache");
                                return Err(LoadError::after_decoder_failure(
                                    audio_key_unavailable,
                                ));
                            }
                        }
                        None => {
                            error!("If the audio file is cached, a cache should exist");
                            return Err(LoadError::after_decoder_failure(audio_key_unavailable));
                        }
                    }

                    // Just try it again
                    continue;
                }
                Err(e) => {
                    playback_failure_diagnostic(PlaybackFailureSite::DecoderOpen, PlaybackFailureDetail::Decoder(&e));
                    error!("Unable to read audio file: {e}");
                    return Err(LoadError::after_decoder_failure(audio_key_unavailable));
                }
            };

            let duration_ms = audio_item.duration_ms;
            let position_ms=Self::initial_position_ms(position_ms,duration_ms,format,self.config.passthrough);

            // Ensure the starting position. Even when we want to play from the beginning,
            // the cursor may have been moved by parsing normalisation data. This may not
            // matter for playback (but won't hurt either), but may be useful for the
            // passthrough decoder.
            // Preserve the requested nonzero position until strict request binding. A codec
            // seek may round its actual position to zero; rebinding that rounded value would
            // incorrectly reacquire continuous-prefix qualification for a nonzero request.
            let strict_remote=is_ogg_vorbis && !(cfg!(feature="passthrough-decoder") && self.config.passthrough);
            let stream_position_ms = if strict_remote {position_ms} else {match decoder.seek(position_ms) {
                Ok(new_position_ms) => new_position_ms,
                Err(e) => {
                    playback_failure_diagnostic(PlaybackFailureSite::DecoderSeek, PlaybackFailureDetail::Decoder(&e));
                    error!(
                        "PlayerTrackLoader::load_track error seeking to starting position {position_ms}: {e}"
                    );
                    return Err(LoadError::Unavailable);
                }
            }};

            // Ensure streaming mode now that we are ready to play from the requested position.
            stream_loader_controller.set_stream_mode();

            let is_explicit = audio_item.is_explicit;

            info!("<{}> ({} ms) loaded", audio_item.name, duration_ms);

            return Ok(PlayerLoadedTrackData {
                decoder,
                normalisation_data,
                stream_loader_controller,
                audio_item,
                bytes_per_second,
                duration_ms,
                stream_position_ms,
                is_explicit,
            });
        }
    }

    async fn load_local_track(
        &self,
        track_uri: SpotifyUri,
        position_ms: u32,
    ) -> Option<PlayerLoadedTrackData> {
        info!("Loading local file with Spotify URI <{}>", track_uri);

        let SpotifyUri::Local { duration, .. } = track_uri else {
            error!("Unable to determine track duration for local file: not a local file URI");
            return None;
        };

        let entry = self.local_file_lookup.get(&track_uri);

        let Some(path) = entry else {
            error!("Unable to find file path for local file <{track_uri}>");
            return None;
        };

        let src = match File::open(path) {
            Ok(src) => src,
            Err(e) => {
                error!("Failed to open local file: {e}");
                return None;
            }
        };

        let mut hint = Hint::new();
        if let Some(file_extension) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(file_extension);
        }

        let decoder = match SymphoniaDecoder::new(src, hint) {
            Ok(decoder) => decoder,
            Err(e) => {
                error!("Error decoding local file: {e}");
                return None;
            }
        };

        let mut decoder = Box::new(decoder);
        let normalisation_data = decoder.normalisation_data().unwrap_or_else(|| {
            warn!("Unable to get normalisation data, continuing with defaults.");
            NormalisationData::default()
        });

        let local_file_metadata = decoder.local_file_metadata().unwrap_or_default();

        let stream_position_ms = match decoder.seek(position_ms) {
            Ok(new_position_ms) => new_position_ms,
            Err(e) => {
                error!(
                    "PlayerTrackLoader::load_local_track error seeking to starting position {position_ms}: {e}"
                );
                return None;
            }
        };

        let file_size = fs::metadata(path).ok()?.len();
        let bytes_per_second = (file_size / duration.as_secs()) as usize;

        let stream_loader_controller = StreamLoaderController::from_local_file(file_size);

        let name = local_file_metadata.name.unwrap_or_default();

        info!("Loaded <{name}> from path <{}>", path.display());

        Some(PlayerLoadedTrackData {
            decoder,
            normalisation_data,
            stream_loader_controller,
            bytes_per_second,
            duration_ms: duration.as_millis() as u32,
            stream_position_ms,
            is_explicit: false,
            audio_item: AudioItem {
                duration_ms: duration.as_millis() as u32,
                uri: track_uri.to_uri().unwrap_or_default(),
                track_id: track_uri,
                files: Default::default(),
                name,
                // We can't get a CoverImage.URL for the track image, applications will have to parse the file metadata themselves using unique_fields.path
                covers: vec![],
                language: local_file_metadata
                    .language
                    .map(|val| vec![val])
                    .unwrap_or_default(),
                is_explicit: false,
                availability: Ok(()),
                alternatives: None,
                unique_fields: UniqueFields::Local {
                    artists: local_file_metadata.artists,
                    album: local_file_metadata.album,
                    album_artists: local_file_metadata.album_artists,
                    number: local_file_metadata.number,
                    disc_number: local_file_metadata.disc_number,
                    path: path.to_path_buf(),
                },
            },
        })
    }
}

impl Future for PlayerInternal {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // While this is written as a future, it still contains blocking code.
        // It must be run on its own thread.
        let passthrough = self.config.passthrough;
        // The loop runs through consecutive packets until pause, stop or load.
        // Keep PCM local to this poll, independent of the decoder and callbacks.
        let mut sample_buffer = None;

        loop {
            let mut all_futures_completed_or_not_ready = true;

            // process commands that were sent to us
            let cmd = match self.commands.poll_recv(cx) {
                Poll::Ready(None) => return Poll::Ready(()), // client has disconnected - shut down.
                Poll::Ready(Some(cmd)) => {
                    all_futures_completed_or_not_ready = false;
                    Some(cmd)
                }
                _ => None,
            };

            if let Some(cmd) = cmd {
                if let Err(e) = self.handle_command(cmd) {
                    error!("Error handling command: {e}");
                }
            }

            // Handle loading of a new track to play
            if let PlayerState::Loading {
                ref mut loader,
                ref track_id,
                start_playback,
                play_request_id,
            } = self.state
            {
                // The loader may be terminated if we are trying to load the same track
                // as before, and that track failed to open before.
                let track_id = track_id.clone();

                if !loader.as_mut().is_terminated() {
                    match loader.as_mut().poll(cx) {
                        Poll::Ready(Ok(loaded_track)) => {
                            if loaded_track
                                .stream_loader_controller
                                .load_cancellation()
                                .as_ref()
                                .is_some_and(LoadCancellation::is_cancelled)
                            {
                                continue;
                            }
                            self.start_playback(
                                track_id,
                                play_request_id,
                                loaded_track,
                                start_playback,
                            );
                            if let PlayerState::Loading { .. } = self.state {
                                error!("The state wasn't changed by start_playback()");
                                exit(1);
                            }
                        }
                        Poll::Ready(Err(LoadError::Unavailable)) => {
                            error!("Skipping to next track, unable to load track <{track_id:?}>");
                            self.send_event(PlayerEvent::Unavailable {
                                track_id,
                                play_request_id,
                            })
                        }
                        Poll::Ready(Err(LoadError::AudioKeyUnavailable)) => {
                            error!("Unable to play track <{track_id:?}> without its audio key");
                            self.send_event(PlayerEvent::AudioKeyUnavailable {
                                track_id,
                                play_request_id,
                            });
                            self.handle_player_stop();
                        }
                        // An explicit control cancellation is neither unavailability nor EOF.
                        Poll::Ready(Err(LoadError::Cancelled)) => (),
                        Poll::Pending => (),
                    }
                }
            }

            // handle pending preload requests.
            if let PlayerPreload::Loading {
                ref mut loader,
                ref track_id,
            } = self.preload
            {
                let track_id = track_id.clone();
                match loader.as_mut().poll(cx) {
                    Poll::Ready(Ok(loaded_track)) => {
                        if loaded_track
                            .stream_loader_controller
                            .load_cancellation()
                            .as_ref()
                            .is_some_and(LoadCancellation::is_cancelled)
                        {
                            self.preload = PlayerPreload::None;
                            continue;
                        }
                        self.send_event(PlayerEvent::Preloading {
                            track_id: track_id.clone(),
                        });
                        self.preload = PlayerPreload::Ready {
                            track_id,
                            loaded_track: Box::new(loaded_track),
                        };
                    }
                    Poll::Ready(Err(error)) => {
                        debug!("Unable to preload {track_id:?}");
                        self.preload = PlayerPreload::None;
                        if matches!(error, LoadError::AudioKeyUnavailable | LoadError::Cancelled) {
                            continue;
                        }
                        // Let Spirc know that the track was unavailable.
                        if let PlayerState::Playing {
                            play_request_id, ..
                        }
                        | PlayerState::Paused {
                            play_request_id, ..
                        } = self.state
                        {
                            self.send_event(PlayerEvent::Unavailable {
                                track_id,
                                play_request_id,
                            });
                        }
                    }
                    Poll::Pending => (),
                }
            }

            if self.state.is_playing() {
                let packet_cancellation = self.load_cancellations.clone();
                if !self.ensure_sink_running() {
                    continue;
                }

                if let PlayerState::Playing {
                    ref track_id,
                    play_request_id,
                    ref mut decoder,
                    normalisation_factor,
                    ref mut stream_position_ms,
                    ref mut reported_nominal_start_time,
                    ..
                } = self.state
                {
                    let track_id = track_id.clone();
                    let packet = decoder.next_packet_into(&mut sample_buffer);
                    if packet_cancellation.current_cancelled() {
                        continue;
                    }
                    match packet {
                        Ok(result) => {
                            if let Some((ref packet_position, ref packet)) = result {
                                let new_stream_position_ms = packet_position.position_ms;
                                let expected_position_ms = std::mem::replace(
                                    &mut *stream_position_ms,
                                    new_stream_position_ms,
                                );

                                if !passthrough {
                                    match packet.samples() {
                                        Ok(_) => {
                                            let new_stream_position = Duration::from_millis(
                                                new_stream_position_ms as u64,
                                            );

                                            let now = Instant::now();

                                            // Only notify if we're skipped some packets *or* we are behind.
                                            // If we're ahead it's probably due to a buffer of the backend
                                            // and we're actually in time.
                                            let notify_about_position =
                                                match *reported_nominal_start_time {
                                                    None => true,
                                                    Some(reported_nominal_start_time) => {
                                                        let mut notify = false;

                                                        if packet_position.skipped {
                                                            if let Some(ahead) = new_stream_position
                                                                .checked_sub(Duration::from_millis(
                                                                    expected_position_ms as u64,
                                                                ))
                                                            {
                                                                notify |=
                                                                    ahead >= Duration::from_secs(1)
                                                            }
                                                        }

                                                        if let Some(lag) = now
                                                            .checked_duration_since(
                                                                reported_nominal_start_time,
                                                            )
                                                        {
                                                            if let Some(lag) =
                                                                lag.checked_sub(new_stream_position)
                                                            {
                                                                notify |=
                                                                    lag >= Duration::from_secs(1)
                                                            }
                                                        }

                                                        notify
                                                    }
                                                };

                                            if notify_about_position {
                                                *reported_nominal_start_time =
                                                    now.checked_sub(new_stream_position);
                                                self.send_event(PlayerEvent::PositionCorrection {
                                                    play_request_id,
                                                    track_id: track_id.clone(),
                                                    position_ms: new_stream_position_ms,
                                                });
                                            }

                                            if let Some(interval) =
                                                self.config.position_update_interval
                                            {
                                                let last_progress_update_since_ms =
                                                    now.duration_since(self.last_progress_update);

                                                if last_progress_update_since_ms > interval {
                                                    self.last_progress_update = now;
                                                    self.send_event(PlayerEvent::PositionChanged {
                                                        play_request_id,
                                                        track_id,
                                                        position_ms: new_stream_position_ms,
                                                    });
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            if packet_cancellation.current_cancelled() {
                                                continue;
                                            }
                                            error!(
                                                "Skipping to next track, unable to decode samples for track <{track_id:?}>: {e:?}"
                                            );
                                            self.finish_track(TerminalReason::SampleFailure);
                                            continue;
                                        }
                                    }
                                }
                            }

                            self.handle_packet(result, normalisation_factor);
                        }
                        Err(e) => {
                            error!(
                                "Skipping to next track, unable to get next packet for track <{track_id:?}>: {e:?}"
                            );
                            self.finish_track_with_diagnostic(if matches!(&e,DecoderError::MalformedPacket|DecoderError::SampleDecode) {
                                TerminalReason::DecodeFailure
                            } else {TerminalReason::ReadFailure}, Some(&e));
                        }
                    }
                } else {
                    error!("PlayerInternal poll: Invalid PlayerState");
                    exit(1);
                };
            }

            if let PlayerState::Playing {
                ref track_id,
                play_request_id,
                duration_ms,
                stream_position_ms,
                ref mut stream_loader_controller,
                ref mut suggested_to_preload_next_track,
                ..
            }
            | PlayerState::Paused {
                ref track_id,
                play_request_id,
                duration_ms,
                stream_position_ms,
                ref mut stream_loader_controller,
                ref mut suggested_to_preload_next_track,
                ..
            } = self.state
            {
                let track_id = track_id.clone();

                if (!*suggested_to_preload_next_track)
                    && ((duration_ms as i64 - stream_position_ms as i64)
                        < PRELOAD_NEXT_TRACK_BEFORE_END_DURATION_MS as i64)
                    && stream_loader_controller.range_to_end_available()
                {
                    *suggested_to_preload_next_track = true;
                    self.send_event(PlayerEvent::TimeToPreloadNextTrack {
                        track_id,
                        play_request_id,
                    });
                }
            }

            if (!self.state.is_playing()) && all_futures_completed_or_not_ready {
                return Poll::Pending;
            }
        }
    }
}

impl PlayerInternal {
    fn ensure_sink_running(&mut self) -> bool {
        if self.sink_status != SinkStatus::Running {
            trace!("== Starting sink ==");
            if let Some(callback) = &mut self.sink_event_callback {
                callback(SinkStatus::Running);
            }
            match self.sink.start() {
                Ok(()) => self.sink_status = SinkStatus::Running,
                Err(e) => {
                    playback_failure_diagnostic(PlaybackFailureSite::SinkStart, PlaybackFailureDetail::Sink);
                    error!("{e}");
                    self.fail_sink();
                    return false;
                }
            }
        }
        true
    }

    fn fail_sink(&mut self) {
        let (track_id,play_request_id)=match &self.state {
            PlayerState::Playing {track_id,play_request_id,..}
            | PlayerState::Paused {track_id,play_request_id,..}=>(track_id.clone(),*play_request_id),
            _=>return,
        };
        // Sink failure ends this request. Drop the decoder rather than retaining
        // it in Paused/EndOfTrack, where a later Play or same-track reuse could revive it.
        self.state=PlayerState::Stopped;
        let sink_stopped=self.stop_sink_for_terminal().is_ok();
        self.send_event(PlayerEvent::TrackTerminated {track_id,play_request_id,
            reason:TerminalReason::SinkFailure,sink_stopped,structural_evidence:None});
    }

    /// Fallible termination boundary. Ordinary command behavior remains unchanged.
    fn stop_sink_for_terminal(&mut self) -> SinkResult<()> {
        self.finish_sink_for_terminal(false)
    }

    fn finish_sink_for_terminal(&mut self,natural_eof:bool) -> SinkResult<()> {
        if self.sink_status==SinkStatus::Running {terminal_sink_action(self.sink.as_mut(),natural_eof)?;}
        self.sink_status=SinkStatus::Closed;
        if let Some(callback)=&mut self.sink_event_callback {callback(SinkStatus::Closed);}
        Ok(())
    }

    fn finish_track(&mut self,reason:TerminalReason) {
        self.finish_track_with_diagnostic(reason, None);
    }

    fn finish_track_with_diagnostic(&mut self,reason:TerminalReason,error:Option<&DecoderError>) {
        playback_failure_diagnostic(PlaybackFailureSite::Terminal, PlaybackFailureDetail::Terminal(reason));
        if reason==TerminalReason::SinkFailure {
            self.fail_sink();
            return;
        }
        // Change state once before stopping: another poll can never repeat this terminal.
        if matches!(self.state,PlayerState::Paused {..}) {self.state.paused_to_playing();}
        if !self.state.is_playing() {return;}
        if std::env::var_os("DISC_TERMINAL_DIAGNOSTIC").as_deref() == Some(std::ffi::OsStr::new("1")) {
            let request = match &self.state {PlayerState::Playing {play_request_id,..} => *play_request_id, _ => 0};
            let snapshot = self.state.decoder().map(|decoder| decoder.terminal_diagnostic(request)).unwrap_or_default();
            let line = terminal_diagnostic_line(reason, error, snapshot);
            if line.len() <= 2048 {
                // Diagnostic publication is best-effort, never a playback/admission decision.
                librespot_core::disc_eprintln!("{}",line.trim_end_matches('\n'));
            }
        }
        // Capture from this exact decoder before moving it or waiting for remote STOP ACK.
        let structural_evidence=if reason==TerminalReason::DecoderExhausted {
            self.state.decoder().and_then(|decoder|decoder.structural_evidence())
        } else {None};
        self.state.playing_to_end_of_track();
        let (track_id,play_request_id)=match &self.state {
            PlayerState::EndOfTrack {track_id,play_request_id,..}=>(track_id.clone(),*play_request_id),
            _=>return,
        };
        let reason=if reason==TerminalReason::DecoderExhausted &&
            !structural_evidence.as_ref().is_some_and(|proof|proof.complete_for(play_request_id)
                || (self.seeked_request==Some(play_request_id) && proof.exhausted_after_seek_for(play_request_id))) {
            TerminalReason::ReadFailure
        } else {reason};
        let sink_stopped=self.finish_sink_for_terminal(reason==TerminalReason::DecoderExhausted).is_ok();
        let reason=if reason==TerminalReason::DecoderExhausted && !sink_stopped {TerminalReason::SinkStopFailure}else{reason};
        self.send_event(PlayerEvent::TrackTerminated {track_id,play_request_id,reason,sink_stopped,structural_evidence});
    }

    fn ensure_sink_stopped(&mut self, temporarily: bool) -> bool {
        match self.sink_status {
            SinkStatus::Running => {
                trace!("== Stopping sink ==");
                match self.sink.stop() {
                    Ok(()) => {
                        self.sink_status = if temporarily {
                            SinkStatus::TemporarilyClosed
                        } else {
                            SinkStatus::Closed
                        };
                        if let Some(callback) = &mut self.sink_event_callback {
                            callback(self.sink_status);
                        }
                    }
                    Err(_) => {
                        // A lost STOP acknowledgement ends this request. Never
                        // retry STOP, announce a successful Pause/Stop or exit
                        // the process that also owns the session and catalog.
                        self.sink_status = SinkStatus::Closed;
                        let reason = TerminalReason::SinkStopFailure;
                        playback_failure_diagnostic(
                            PlaybackFailureSite::Terminal, PlaybackFailureDetail::Terminal(reason),
                        );
                        match mem::replace(&mut self.state, PlayerState::Stopped) {
                            PlayerState::Playing { track_id, play_request_id, .. }
                            | PlayerState::Paused { track_id, play_request_id, .. }
                            | PlayerState::EndOfTrack { track_id, play_request_id, .. }
                            | PlayerState::Loading { track_id, play_request_id, .. } => {
                                self.send_event(PlayerEvent::TrackTerminated {
                                    track_id, play_request_id, reason,
                                    sink_stopped: false, structural_evidence: None,
                                });
                            }
                            PlayerState::Stopped | PlayerState::Invalid => (),
                        }
                        return false;
                    }
                }
            }
            SinkStatus::TemporarilyClosed => {
                if !temporarily {
                    self.sink_status = SinkStatus::Closed;
                    if let Some(callback) = &mut self.sink_event_callback {
                        callback(SinkStatus::Closed);
                    }
                }
            }
            SinkStatus::Closed => (),
        }
        true
    }

    fn handle_player_stop(&mut self) {
        match self.state {
            PlayerState::Playing {
                ref track_id,
                play_request_id,
                ..
            }
            | PlayerState::Paused {
                ref track_id,
                play_request_id,
                ..
            }
            | PlayerState::EndOfTrack {
                ref track_id,
                play_request_id,
                ..
            }
            | PlayerState::Loading {
                ref track_id,
                play_request_id,
                ..
            } => {
                let track_id = track_id.clone();

                if !self.ensure_sink_stopped(false) { return; }
                self.send_event(PlayerEvent::Stopped {
                    track_id,
                    play_request_id,
                });
                self.state = PlayerState::Stopped;
            }
            PlayerState::Stopped => (),
            PlayerState::Invalid => {
                error!("PlayerInternal::handle_player_stop in invalid state");
                exit(1);
            }
        }
    }

    fn handle_play(&mut self) {
        match self.state {
            PlayerState::Paused {
                ref track_id,
                play_request_id,
                stream_position_ms,
                ..
            } => {
                let track_id = track_id.clone();

                self.state.paused_to_playing();
                if !self.ensure_sink_running() {
                    return;
                }
                self.send_event(PlayerEvent::Playing {
                    track_id,
                    play_request_id,
                    position_ms: stream_position_ms,
                });
            }
            PlayerState::Loading {
                ref mut start_playback,
                ..
            } => {
                *start_playback = true;
            }
            _ => error!("Player::play called from invalid state: {:?}", self.state),
        }
    }

    fn handle_pause(&mut self) {
        match self.state {
            // A Pause queued during fallible terminal drain is already quiescent.
            // Its adapter settles the admitted control from the terminal ACK;
            // there is no Paused callback, second STOP or metadata-bearing log.
            PlayerState::EndOfTrack { .. } if self.sink_status==SinkStatus::Closed => (),
            PlayerState::Paused { .. } => { self.ensure_sink_stopped(false); }
            PlayerState::Playing {
                ref track_id,
                play_request_id,
                stream_position_ms,
                ..
            } => {
                let track_id = track_id.clone();

                self.state.playing_to_paused();

                if !self.ensure_sink_stopped(false) { return; }
                self.send_event(PlayerEvent::Paused {
                    track_id,
                    play_request_id,
                    position_ms: stream_position_ms,
                });
            }
            PlayerState::Loading {
                ref mut start_playback,
                ..
            } => {
                *start_playback = false;
            }
            _ => error!("Player::pause called from invalid state: {:?}", self.state),
        }
    }

    fn handle_packet(
        &mut self,
        packet: Option<(AudioPacketPosition, AudioPacket)>,
        normalisation_factor: f64,
    ) {
        if self.load_cancellations.current_cancelled() {
            return;
        }
        match packet {
            Some((_, mut packet)) => {
                if !packet.is_empty() {
                    if let Ok(data) = packet.samples_mut() {
                        // Get the volume for the packet. In the case of hardware volume control
                        // this will always be 1.0 (no change).
                        let volume = self.volume_getter.attenuation_factor();

                        // For the basic normalisation method, a normalisation factor of 1.0
                        // indicates that there is nothing to normalise (all samples should pass
                        // unaltered). For the dynamic method, there may still be peaks that we
                        // want to shave off.
                        //
                        // No matter the case we apply volume attenuation last if there is any.
                        match (self.config.normalisation, self.config.normalisation_method) {
                            (false, _) => {
                                if volume < 1.0 {
                                    for sample in data.iter_mut() {
                                        *sample *= volume;
                                    }
                                }
                            }
                            (true, NormalisationMethod::Dynamic) => {
                                // zero-cost shorthands
                                let threshold_db = self.config.normalisation_threshold_dbfs;
                                let knee_db = self.config.normalisation_knee_db;
                                let attack_cf = self.config.normalisation_attack_cf;
                                let release_cf = self.config.normalisation_release_cf;

                                for sample in data.iter_mut() {
                                    // Feedforward limiter in the log domain
                                    // After: Giannoulis, D., Massberg, M., & Reiss, J.D. (2012).
                                    // Digital Dynamic Range Compressor Design—A Tutorial and
                                    // Analysis. Journal of The Audio Engineering Society, 60,
                                    // 399-408.

                                    // This implementation assumes audio is stereo.

                                    // step 0: apply gain stage
                                    *sample *= normalisation_factor;

                                    // step 1-4: half-wave rectification and conversion into dB, and
                                    // gain computer with soft knee and subtractor
                                    let limiter_db = {
                                        // Add slight DC offset. Some samples are silence, which is
                                        // -inf dB and gets the limiter stuck. Adding a small
                                        // positive offset prevents this.
                                        *sample += f64::MIN_POSITIVE;

                                        let bias_db = ratio_to_db(sample.abs()) - threshold_db;
                                        let knee_boundary_db = bias_db * 2.0;
                                        if knee_boundary_db < -knee_db {
                                            0.0
                                        } else if knee_boundary_db.abs() <= knee_db {
                                            let term = knee_boundary_db + knee_db;
                                            term * term * self.normalisation_knee_factor
                                        } else {
                                            bias_db
                                        }
                                    };

                                    // track left/right channel
                                    let channel = self.normalisation_channel;
                                    self.normalisation_channel ^= 1;

                                    // step 5: smooth, decoupled peak detector for each channel
                                    // Use direct references to reduce repeated array indexing
                                    let integrator = &mut self.normalisation_integrators[channel];
                                    let peak = &mut self.normalisation_peaks[channel];

                                    *integrator = f64::max(
                                        limiter_db,
                                        release_cf * *integrator + (1.0 - release_cf) * limiter_db,
                                    );
                                    *peak = attack_cf * *peak + (1.0 - attack_cf) * *integrator;

                                    // steps 6-8: conversion into level and multiplication into gain
                                    // stage. Find maximum peak across both channels to couple the
                                    // gain and maintain stereo imaging.
                                    let max_peak = f64::max(
                                        self.normalisation_peaks[0],
                                        self.normalisation_peaks[1],
                                    );
                                    *sample *= db_to_ratio(-max_peak) * volume;
                                }
                            }
                            (true, NormalisationMethod::Basic) => {
                                if normalisation_factor < 1.0 || volume < 1.0 {
                                    for sample in data.iter_mut() {
                                        *sample *= normalisation_factor * volume;
                                    }
                                }
                            }
                        }
                    }

                    if let Err(e) = self.sink.write(packet, &mut self.converter) {
                        playback_failure_diagnostic(PlaybackFailureSite::SinkWrite, PlaybackFailureDetail::Sink);
                        error!("{e}");
                        self.finish_track(TerminalReason::SinkFailure);
                    }
                }
            }

            None => self.finish_track(TerminalReason::DecoderExhausted),
        }
    }

    fn start_playback(
        &mut self,
        track_id: SpotifyUri,
        play_request_id: u64,
        mut loaded_track: PlayerLoadedTrackData,
        start_playback: bool,
    ) {
        // Every adopted Load, including reuse and preloads, acquires a new proof epoch.
        // A failed bind never starts output or reuses the preceding decoder's certificate.
        self.seeked_request = None;
        let initial_seek = loaded_track.stream_position_ms != 0;
        match loaded_track.decoder.bind_play_request(play_request_id,loaded_track.stream_position_ms) {
            Ok(position)=>{
                loaded_track.stream_position_ms=position;
                // Binding performs the strict initial seek. Keep the request even
                // if codec rounding reports zero; this is suffix exhaustion only.
                if initial_seek { self.seeked_request = Some(play_request_id); }
            },
            Err(error)=>{
                playback_failure_diagnostic(PlaybackFailureSite::RequestBind, PlaybackFailureDetail::Decoder(&error));
                self.state = PlayerState::EndOfTrack {
                    track_id: track_id.clone(), play_request_id, loaded_track: loaded_track.into_reusable(),
                };
                let sink_stopped=self.stop_sink_for_terminal().is_ok();
                self.send_event(PlayerEvent::TrackTerminated {track_id,play_request_id,
                    reason:TerminalReason::ReadFailure,sink_stopped,structural_evidence:None});
                return;
            }
        }
        if self.sink_status==SinkStatus::Running && self.sink.flush().is_err() {
            self.state=PlayerState::Stopped;
            drop(loaded_track);
            let sink_stopped=self.stop_sink_for_terminal().is_ok();
            self.send_event(PlayerEvent::TrackTerminated {track_id,play_request_id,
                reason:TerminalReason::SinkFailure,sink_stopped,structural_evidence:None});
            return;
        }
        let current = loaded_track.stream_loader_controller.load_cancellation();
        *self
            .load_cancellations
            .current
            .lock()
            .expect("current cancellation registry poisoned") =
            current.as_ref().map(LoadCancellation::downgrade);
        let audio_item = Box::new(loaded_track.audio_item.clone());

        self.send_event(PlayerEvent::TrackChanged { audio_item });

        let position_ms = loaded_track.stream_position_ms;

        let mut config = self.config.clone();
        if config.normalisation_type == NormalisationType::Auto {
            if self.auto_normalise_as_album {
                config.normalisation_type = NormalisationType::Album;
            } else {
                config.normalisation_type = NormalisationType::Track;
            }
        };
        let normalisation_factor =
            NormalisationData::get_factor(&config, loaded_track.normalisation_data);
        if let Some(report) = &config.normalisation_report {
            let reported = if config.normalisation {
                normalisation_factor
            } else {
                1.0
            };
            report.store(reported.to_bits(), std::sync::atomic::Ordering::Relaxed);
        }

        if start_playback {
            let playing=PlayerEvent::Playing {track_id:track_id.clone(),play_request_id,position_ms};
            self.state = PlayerState::Playing {
                track_id,
                play_request_id,
                decoder: loaded_track.decoder,
                audio_item: loaded_track.audio_item,
                normalisation_data: loaded_track.normalisation_data,
                normalisation_factor,
                stream_loader_controller: loaded_track.stream_loader_controller,
                duration_ms: loaded_track.duration_ms,
                bytes_per_second: loaded_track.bytes_per_second,
                stream_position_ms: loaded_track.stream_position_ms,
                reported_nominal_start_time: Instant::now()
                    .checked_sub(Duration::from_millis(position_ms as u64)),
                suggested_to_preload_next_track: false,
                is_explicit: loaded_track.is_explicit,
            };
            if !self.ensure_sink_running() {
                return;
            }
            self.send_event(playing);
        } else {
            if !self.ensure_sink_stopped(false) { return; }

            self.state = PlayerState::Paused {
                track_id: track_id.clone(),
                play_request_id,
                decoder: loaded_track.decoder,
                audio_item: loaded_track.audio_item,
                normalisation_data: loaded_track.normalisation_data,
                normalisation_factor,
                stream_loader_controller: loaded_track.stream_loader_controller,
                duration_ms: loaded_track.duration_ms,
                bytes_per_second: loaded_track.bytes_per_second,
                stream_position_ms: loaded_track.stream_position_ms,
                suggested_to_preload_next_track: false,
                is_explicit: loaded_track.is_explicit,
            };

            self.send_event(PlayerEvent::Paused {
                track_id,
                play_request_id,
                position_ms,
            });
        }
    }

    fn handle_command_load(
        &mut self,
        track_id: SpotifyUri,
        play_request_id_option: Option<u64>,
        play: bool,
        position_ms: u32,
        cancellation: Option<LoadCancellation>,
        prepared: Option<PreparedAudio>,
    ) -> PlayerResult {
        let play_request_id =
            play_request_id_option.unwrap_or(self.play_request_id_generator.get());

        if !self.config.gapless && !self.ensure_sink_stopped(play) {
            return Err(Error::internal("Audio output could not stop for a new load"));
        }
        self.send_event(PlayerEvent::PlayRequestIdChanged { play_request_id });

        if matches!(self.state, PlayerState::Invalid) {
            return Err(Error::internal(format!(
                "Player::handle_command_load called from invalid state: {:?}",
                self.state
            )));
        }

        if cancellation
            .as_ref()
            .is_some_and(LoadCancellation::is_cancelled)
        {
            // A Stop may precede native dispatch. Bind the queued load identity
            // without opening metadata, a decoder, a sink, or any network work.
            self.send_event(PlayerEvent::Loading {
                track_id: track_id.clone(),
                play_request_id,
                position_ms,
            });
            self.state = PlayerState::Loading {
                track_id,
                play_request_id,
                start_playback: false,
                loader: Box::pin(async { Err(LoadError::Cancelled) }.fuse()),
            };
            return Ok(());
        }
        if let Some(prepared) = prepared {
            self.send_event(PlayerEvent::Loading {track_id: track_id.clone(), play_request_id, position_ms});
            self.preload = PlayerPreload::None;
            self.state = PlayerState::Loading {
                track_id: track_id.clone(), play_request_id, start_playback: play,
                loader: Box::pin(self.load_track(track_id, position_ms, cancellation, Some(prepared))),
            };
            return Ok(());
        }
        // Now we check at different positions whether we already have a pre-loaded version
        // of this track somewhere. If so, use it and return.

        // Check if there's a matching loaded track in the EndOfTrack player state.
        // This is the case if we're repeating the same track again.
        if let PlayerState::EndOfTrack {
            track_id: previous_track_id,
            loaded_track: Some(_),
            ..
        } = &self.state
        {
            if *previous_track_id == track_id {
                // Every accepted Load must establish its fresh identity before
                // TrackChanged/Playing, including reuse of the exhausted decoder.
                self.send_event(PlayerEvent::Loading {track_id:track_id.clone(),play_request_id,position_ms});
                let mut loaded_track = match mem::replace(&mut self.state, PlayerState::Invalid) {
                    PlayerState::EndOfTrack { loaded_track: Some(loaded_track), .. } => loaded_track,
                    _ => {
                        return Err(Error::internal(format!(
                            "PlayerInternal::handle_command_load repeating the same track: invalid state: {:?}",
                            self.state
                        )));
                    }
                };

                loaded_track.stream_position_ms = position_ms;
                self.preload = PlayerPreload::None;
                self.start_playback(track_id, play_request_id, loaded_track, play);
                if let PlayerState::Invalid = self.state {
                    return Err(Error::internal(format!(
                        "PlayerInternal::handle_command_load repeating the same track: start_playback() did not transition to valid player state: {:?}",
                        self.state
                    )));
                }
                return Ok(());
            }
        }

        // Check if we are already playing the track. If so, just do a seek and update our info.
        if matches!(&self.state,PlayerState::Playing {track_id:current,..}|PlayerState::Paused {track_id:current,..} if *current==track_id) {
            self.send_event(PlayerEvent::Loading {track_id:track_id.clone(),play_request_id,position_ms});
        }
        if let PlayerState::Playing {
            track_id: ref current_track_id,
            ref mut stream_position_ms,
            ..
        }
        | PlayerState::Paused {
            track_id: ref current_track_id,
            ref mut stream_position_ms,
            ..
        } = self.state
        {
            if *current_track_id == track_id {
                // we can use the current decoder. Ensure it's at the correct position.
                if position_ms != *stream_position_ms {
                    *stream_position_ms = position_ms;
                }

                // Move the info from the current state into a PlayerLoadedTrackData so we can use
                // the usual code path to start playback.
                let old_state = mem::replace(&mut self.state, PlayerState::Invalid);

                if let PlayerState::Playing {
                    stream_position_ms,
                    decoder,
                    audio_item,
                    stream_loader_controller,
                    bytes_per_second,
                    duration_ms,
                    normalisation_data,
                    is_explicit,
                    ..
                }
                | PlayerState::Paused {
                    stream_position_ms,
                    decoder,
                    audio_item,
                    stream_loader_controller,
                    bytes_per_second,
                    duration_ms,
                    normalisation_data,
                    is_explicit,
                    ..
                } = old_state
                {
                    let loaded_track = PlayerLoadedTrackData {
                        decoder,
                        normalisation_data,
                        stream_loader_controller,
                        audio_item,
                        bytes_per_second,
                        duration_ms,
                        stream_position_ms,
                        is_explicit,
                    };

                    self.preload = PlayerPreload::None;
                    self.start_playback(track_id, play_request_id, loaded_track, play);

                    if let PlayerState::Invalid = self.state {
                        return Err(Error::internal(format!(
                            "PlayerInternal::handle_command_load already playing this track: start_playback() did not transition to valid player state: {:?}",
                            self.state
                        )));
                    }

                    return Ok(());
                } else {
                    return Err(Error::internal(format!(
                        "PlayerInternal::handle_command_load already playing this track: invalid state: {:?}",
                        self.state
                    )));
                }
            }
        }

        // Check if the requested track has been preloaded already. If so use the preloaded data.
        if let PlayerPreload::Ready {
            track_id: loaded_track_id,
            ..
        } = &self.preload
        {
            if track_id == *loaded_track_id {
                let preload = std::mem::replace(&mut self.preload, PlayerPreload::None);
                if let PlayerPreload::Ready {
                    track_id,
                    mut loaded_track,
                } = preload
                {
                    loaded_track.stream_position_ms = position_ms;
                    self.start_playback(track_id, play_request_id, *loaded_track, play);
                    return Ok(());
                } else {
                    return Err(Error::internal(format!(
                        "PlayerInternal::handle_command_loading preloaded track: invalid state: {:?}",
                        self.state
                    )));
                }
            }
        }

        self.send_event(PlayerEvent::Loading {
            track_id: track_id.clone(),
            play_request_id,
            position_ms,
        });

        // Try to extract a pending loader from the preloading mechanism
        let loader = if let PlayerPreload::Loading {
            track_id: loaded_track_id,
            ..
        } = &self.preload
        {
            if (track_id == *loaded_track_id) && (position_ms == 0) {
                let mut preload = PlayerPreload::None;
                std::mem::swap(&mut preload, &mut self.preload);
                if let PlayerPreload::Loading { loader, .. } = preload {
                    Some(loader)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        self.preload = PlayerPreload::None;

        // If we don't have a loader yet, create one from scratch.
        let loader = loader.unwrap_or_else(|| {
            Box::pin(self.load_track(track_id.clone(), position_ms, cancellation, None))
        });

        // Set ourselves to a loading state.
        self.state = PlayerState::Loading {
            track_id,
            play_request_id,
            start_playback: play,
            loader,
        };

        Ok(())
    }

    fn handle_command_preload(&mut self, track_id: SpotifyUri) {
        debug!("Preloading track");
        let mut preload_track = true;
        // check whether the track is already loaded somewhere or being loaded.
        if let PlayerPreload::Loading {
            track_id: currently_loading,
            ..
        }
        | PlayerPreload::Ready {
            track_id: currently_loading,
            ..
        } = &self.preload
        {
            if *currently_loading == track_id {
                // we're already preloading the requested track.
                preload_track = false;
            } else {
                // we're preloading something else - cancel it.
                self.preload = PlayerPreload::None;
            }
        }

        if let PlayerState::Playing {
            track_id: current_track_id,
            ..
        }
        | PlayerState::Paused {
            track_id: current_track_id,
            ..
        }
        | PlayerState::EndOfTrack {
            track_id: current_track_id,
            loaded_track: Some(_),
            ..
        } = &self.state
        {
            if *current_track_id == track_id {
                // we already have the requested track loaded.
                preload_track = false;
            }
        }

        // schedule the preload of the current track if desired.
        if preload_track {
            let loader = self.load_track(track_id.clone(), 0, None, None);
            self.preload = PlayerPreload::Loading {
                track_id,
                loader: Box::pin(loader),
            }
        }
    }

    fn handle_command_seek(&mut self, position_ms: u32) -> PlayerResult {
        self.seeked_request=None;
        // When we are still loading, the user may immediately ask to
        // seek to another position yet the decoder won't be ready for
        // that. In this case just restart the loading process but
        // with the requested position.
        if let PlayerState::Loading {
            ref track_id,
            play_request_id,
            start_playback,
            ..
        } = self.state
        {
            return self.handle_command_load(
                track_id.clone(),
                Some(play_request_id),
                start_playback,
                position_ms,
                None,
                None,
            );
        }

        let seek_result = self.state.decoder().map(|decoder|decoder.seek(position_ms));
        // Stop/Load/close cancels source I/O before its queued command is handled.
        // A cancelled seek must not publish Seeked, ReadFailure or a natural end.
        if self.load_cancellations.current_cancelled() {
            return Ok(());
        }
        if let Some(result) = seek_result {
            match result {
                Ok(new_position_ms) => {
                    if self.sink_status == SinkStatus::Running && self.sink.flush().is_err() {
                        self.finish_track(TerminalReason::SinkFailure);
                        return Ok(());
                    }
                    // Stop/Load/close may arrive while synchronous FLUSH waits
                    // for its ACK. The queued command owns cancellation even
                    // when that FLUSH succeeds; do not publish a late rebase.
                    if self.load_cancellations.current_cancelled() {
                        return Ok(());
                    }
                    if let PlayerState::Playing {
                        ref mut stream_position_ms,
                        ref track_id,
                        play_request_id,
                        ..
                    }
                    | PlayerState::Paused {
                        ref mut stream_position_ms,
                        ref track_id,
                        play_request_id,
                        ..
                    } = self.state
                    {
                        *stream_position_ms = new_position_ms;

                        self.seeked_request=Some(play_request_id);
                        self.send_event(PlayerEvent::Seeked {
                            play_request_id,
                            track_id: track_id.clone(),
                            position_ms: new_position_ms,
                        });
                    }
                }
                Err(_) => {
                    self.finish_track(TerminalReason::ReadFailure);
                    return Ok(());
                }
            }
        } else {
            error!("Player::seek called from invalid state: {:?}", self.state);
        }

        // Subsequent decoder reads fetch on demand. Blocking read-ahead here,
        // after Seeked, strands controls outside the resident seek watchdog.

        if let PlayerState::Playing {
            ref mut reported_nominal_start_time,
            ..
        } = self.state
        {
            *reported_nominal_start_time =
                Instant::now().checked_sub(Duration::from_millis(position_ms as u64));
        }

        Ok(())
    }

    fn handle_command(&mut self, cmd: PlayerCommand) -> PlayerResult {
        debug!("command={cmd:?}");
        match cmd {
            PlayerCommand::Load {
                track_id,
                play,
                position_ms,
                cancellation,
                prepared,
            } => self.handle_command_load(track_id, None, play, position_ms, Some(cancellation), prepared)?,

            PlayerCommand::Preload { track_id } => self.handle_command_preload(track_id),

            PlayerCommand::Seek(position_ms) => self.handle_command_seek(position_ms)?,

            PlayerCommand::Play => self.handle_play(),

            PlayerCommand::Pause => self.handle_pause(),

            PlayerCommand::Stop => self.handle_player_stop(),

            PlayerCommand::StopWithCompletion(completed) => {
                let result = if matches!(self.state, PlayerState::Invalid) {
                    Err(())
                } else {
                    match self.sink_status {
                        SinkStatus::Running => self.sink.stop().map_err(|_| ()),
                        _ => Ok(()),
                    }.map(|()| {
                        self.sink_status = SinkStatus::Closed;
                        if let Some(callback) = &mut self.sink_event_callback {
                            callback(SinkStatus::Closed);
                        }
                        // Ordinary Stop retains its original behavior. Its sink
                        // branch is now Closed, so no error is swallowed here.
                        self.handle_player_stop();
                    })
                };
                let _ = completed.send(result);
            }

            PlayerCommand::FixtureDecoder(item,steps,completed)=>{
                if !fixture_decoder_host_guard() || !fixture_script_valid(&steps) || !matches!(self.state,PlayerState::Stopped|PlayerState::EndOfTrack {..}) || self.sink_status==SinkStatus::Running {
                    let _=completed.send(Err(()));return Ok(());
                }
                let track_id=item.track_id.clone();
                let play_request_id=self.play_request_id_generator.get();
                self.send_event(PlayerEvent::PlayRequestIdChanged {play_request_id});
                self.send_event(PlayerEvent::Loading {play_request_id,track_id:track_id.clone(),position_ms:0});
                let duration_ms=item.duration_ms;
                self.start_playback(track_id,play_request_id,PlayerLoadedTrackData {
                    decoder:Box::new(FixtureDecoder {steps:steps.into(),frames:0}),
                    normalisation_data:NormalisationData::default(),
                    stream_loader_controller:StreamLoaderController::from_local_file(1),
                    audio_item:item,bytes_per_second:176400,duration_ms,stream_position_ms:0,is_explicit:false,
                },true);
                let _=completed.send(Ok(()));
            }

            PlayerCommand::FixtureStrictOgg(item,bytes,declared_len,position_ms,paused,source,completed)=>{
                if !fixture_decoder_host_guard() || bytes.is_empty() || bytes.len()>4*1024*1024 || declared_len==0 || declared_len>4*1024*1024 ||
                    !matches!(self.state,PlayerState::Stopped|PlayerState::EndOfTrack {..}) || self.sink_status==SinkStatus::Running {
                    let _=completed.send(Err(()));return Ok(());
                }
                let track_id=item.track_id.clone();
                let play_request_id=self.play_request_id_generator.get();
                let duration_ms=item.duration_ms;
                let position_ms=PlayerTrackLoader::initial_position_ms(position_ms,duration_ms,
                    AudioFileFormat::OGG_VORBIS_160,self.config.passthrough);
                self.send_event(PlayerEvent::PlayRequestIdChanged {play_request_id});
                self.send_event(PlayerEvent::Loading {play_request_id,track_id:track_id.clone(),position_ms});
                let token=source.as_ref().map(|s|s.token.clone());
                if let Some(token)=&token {self.load_cancellations.register(token);}
                let decoder=match fixture_strict_decoder_source(bytes,declared_len,source) {
                    Ok(decoder)=>decoder,
                    Err(())=>{
                        self.state=PlayerState::Stopped;
                        let sink_stopped=self.stop_sink_for_terminal().is_ok();
                        self.send_event(PlayerEvent::TrackTerminated {track_id,play_request_id,
                            reason:TerminalReason::ReadFailure,sink_stopped,structural_evidence:None});
                        let _=completed.send(Err(()));return Ok(());
                    }
                };
                self.start_playback(track_id,play_request_id,PlayerLoadedTrackData {
                    decoder:Box::new(decoder),normalisation_data:NormalisationData::default(),
                    stream_loader_controller:match token {Some(token)=>StreamLoaderController::from_cancellable_local_file(declared_len,token),None=>StreamLoaderController::from_local_file(declared_len)},
                    audio_item:item,bytes_per_second:176400,duration_ms,stream_position_ms:position_ms,is_explicit:false,
                },!paused);
                let _=completed.send(if self.state.is_playing() || (paused && matches!(self.state,PlayerState::Paused {..})) {Ok(())}else{Err(())});
            }

            PlayerCommand::FixtureReuseStrictOgg(bytes,declared_len,completed)=>{
                if !fixture_decoder_host_guard() || bytes.is_empty() || bytes.len()>4*1024*1024 || declared_len==0 || declared_len>4*1024*1024 ||
                    !matches!(self.state,PlayerState::EndOfTrack {loaded_track:Some(_),..}) || self.sink_status==SinkStatus::Running {
                    let _=completed.send(Err(()));return Ok(());
                }
                let decoder=match fixture_strict_decoder(bytes,declared_len) {
                    Ok(decoder)=>decoder,
                    Err(())=>{
                        let track_id=match &self.state {PlayerState::EndOfTrack {track_id,..}=>track_id.clone(),_=>unreachable!()};
                        let play_request_id=self.play_request_id_generator.get();
                        self.send_event(PlayerEvent::PlayRequestIdChanged {play_request_id});
                        self.send_event(PlayerEvent::Loading {play_request_id,track_id:track_id.clone(),position_ms:0});
                        self.state=PlayerState::Stopped;
                        let sink_stopped=self.stop_sink_for_terminal().is_ok();
                        self.send_event(PlayerEvent::TrackTerminated {track_id,play_request_id,
                            reason:TerminalReason::ReadFailure,sink_stopped,structural_evidence:None});
                        let _=completed.send(Err(()));return Ok(());
                    }
                };
                let track_id=match &mut self.state {
                    PlayerState::EndOfTrack {track_id,loaded_track:Some(loaded_track),..}=>{
                        loaded_track.decoder=Box::new(decoder);
                        loaded_track.stream_loader_controller=StreamLoaderController::from_local_file(declared_len);
                        loaded_track.stream_position_ms=0;track_id.clone()
                    },_=>{let _=completed.send(Err(()));return Ok(());},
                };
                let result=self.handle_command_load(track_id,None,true,0,None,None).map_err(|_|());
                let _=completed.send(result.and_then(|()|if self.state.is_playing(){Ok(())}else{Err(())}));
            }

            PlayerCommand::FixtureReuseDecoder(steps,completed)=>{
                if !fixture_decoder_host_guard() || !fixture_script_valid(&steps) || self.sink_status==SinkStatus::Running {
                    let _=completed.send(Err(()));return Ok(());
                }
                let track_id=match &mut self.state {
                    PlayerState::EndOfTrack {track_id,loaded_track:Some(loaded_track),..}=>{
                        loaded_track.decoder=Box::new(FixtureDecoder {steps:steps.into(),frames:0});
                        // Synthetic decoder is already positioned at zero. The
                        // production same-track branch still owns all load events.
                        loaded_track.stream_position_ms=0;
                        track_id.clone()
                    },
                    _=>{let _=completed.send(Err(()));return Ok(());},
                };
                let result=self.handle_command_load(track_id,None,true,0,None,None).map_err(|_|());
                let _=completed.send(result);
            }

            PlayerCommand::FixtureSinkPacket(samples, completed) => {
                if samples.is_empty() || samples.len() > 8192 || !self.state.is_stopped() {
                    return Ok(());
                }
                if self.sink.start().is_err() { return Ok(()); }
                self.sink_status = SinkStatus::Running;
                if self.sink.write(AudioPacket::Samples(samples), &mut self.converter).is_ok() {
                    let _ = completed.send(());
                }
            }

            PlayerCommand::SetSession(session) => self.session = session,

            PlayerCommand::AddEventSender(sender) => self.event_senders.push(sender),

            PlayerCommand::SetSinkEventCallback(callback) => self.sink_event_callback = callback,
            PlayerCommand::SetEventCallback(callback) => self.event_callback = callback,

            PlayerCommand::EmitVolumeChangedEvent(volume) => {
                self.send_event(PlayerEvent::VolumeChanged { volume })
            }

            PlayerCommand::EmitRepeatChangedEvent { context, track } => {
                self.send_event(PlayerEvent::RepeatChanged { context, track })
            }

            PlayerCommand::EmitShuffleChangedEvent(shuffle) => {
                self.send_event(PlayerEvent::ShuffleChanged { shuffle })
            }

            PlayerCommand::EmitAutoPlayChangedEvent(auto_play) => {
                self.send_event(PlayerEvent::AutoPlayChanged { auto_play })
            }

            PlayerCommand::EmitSessionClientChangedEvent {
                client_id,
                client_name,
                client_brand_name,
                client_model_name,
            } => self.send_event(PlayerEvent::SessionClientChanged {
                client_id,
                client_name,
                client_brand_name,
                client_model_name,
            }),

            PlayerCommand::EmitSessionConnectedEvent {
                connection_id,
                user_name,
            } => self.send_event(PlayerEvent::SessionConnected {
                connection_id,
                user_name,
            }),

            PlayerCommand::EmitSessionDisconnectedEvent {
                connection_id,
                user_name,
            } => self.send_event(PlayerEvent::SessionDisconnected {
                connection_id,
                user_name,
            }),

            PlayerCommand::SetAutoNormaliseAsAlbum(setting) => {
                self.auto_normalise_as_album = setting
            }

            PlayerCommand::EmitFilterExplicitContentChangedEvent(filter) => {
                self.send_event(PlayerEvent::FilterExplicitContentChanged { filter });

                if filter {
                    if let PlayerState::Playing {
                        ref track_id,
                        play_request_id,
                        is_explicit,
                        ..
                    }
                    | PlayerState::Paused {
                        ref track_id,
                        play_request_id,
                        is_explicit,
                        ..
                    } = self.state
                    {
                        let track_id = track_id.clone();

                        if is_explicit {
                            warn!(
                                "Currently loaded track is explicit, which client setting forbids -- skipping to next track."
                            );
                            self.finish_track(TerminalReason::ExplicitSkip);
                        }
                    }
                }
            }
        };

        Ok(())
    }

    fn send_event(&mut self, event: PlayerEvent) {
        if let Some(callback) = &self.event_callback {
            callback(&event);
        }
        self.event_senders
            .retain(|sender| sender.send(event.clone()).is_ok());
    }

    fn load_track(
        &mut self,
        spotify_uri: SpotifyUri,
        position_ms: u32,
        cancellation: Option<LoadCancellation>,
        prepared: Option<PreparedAudio>,
    ) -> impl FusedFuture<Output = Result<PlayerLoadedTrackData, LoadError>> + Send + 'static {
        // This method creates a future that returns the loaded stream and associated info.
        // Ideally all work should be done using asynchronous code. However, seek() on the
        // audio stream is implemented in a blocking fashion. Thus, we can't turn it into future
        // easily. Instead we spawn a thread to do the work and return a one-shot channel as the
        // future to work with.

        let token = cancellation.unwrap_or_else(|| {
            let token = LoadCancellation::new();
            self.load_cancellations.register(&token);
            token
        });
        // Construct before spawning/capturing the future: dropping an unpolled receiver cancels.
        let guard = LoadCancelGuard::new(token.clone());
        let loader = PlayerTrackLoader {
            session: self.session.clone(),
            config: self.config.clone(),
            local_file_lookup: self.local_file_lookup.clone(),
            cancellation: token.clone(),
        };

        let (mut result_tx, result_rx) = oneshot::channel();

        // Completed workers remain owned until an explicit join. A worker must
        // not remove/drop its own JoinHandle before its closure has exited.
        reap_finished_loaders(&self.load_handles);
        let handle = tokio::runtime::Handle::current();

        let load_handle = thread::Builder::new().name("disc-loader".into()).spawn(move || {
            let data = handle.block_on(async {
                tokio::select! {biased;
                    _=token.cancelled()=>Err(LoadError::Cancelled),
                    _=result_tx.closed()=>Err(LoadError::Cancelled),
                    data=async {
                        match prepared {
                            Some(p) if p.item.track_id == spotify_uri
                                && spotify_uri.to_uri().ok().as_deref() == Some(p.item.uri.as_str())
                                && p.item.availability.is_ok()
                                && AudioFiles::is_ogg_vorbis(p.format)
                                && p.item.files.len() == 1 && p.item.files.get(&p.format) == Some(&p.file) =>
                                loader.load_remote_file(p.item, p.format, p.file, Some(p.key), p.spool, position_ms).await,
                            Some(_) => Err(LoadError::Unavailable),
                            None => loader.load_track(spotify_uri,position_ms).await,
                        }
                    }=>data,
                }
            });
            let data = if token.is_cancelled() {
                Err(LoadError::Cancelled)
            } else {
                data
            };
            let _ = result_tx.send(data);
        });

        let started = if let Ok(worker) = load_handle {
            let mut handles = self.load_handles.lock().expect(LOAD_HANDLES_POISON_MSG);
            handles.insert(worker.thread().id(), worker);
            true
        } else {
            false
        };

        async move {
            let mut guard = guard;
            // Dropping the unstarted closure cancels its PreparedSpool token.
            // This is a failed load, not a user Stop. Report it immediately.
            if !started {
                playback_failure_diagnostic(PlaybackFailureSite::LoaderClosed, PlaybackFailureDetail::WorkerClosed);
                return Err(LoadError::Unavailable);
            }
            let data = result_rx.await.unwrap_or_else(|_| {
                playback_failure_diagnostic(PlaybackFailureSite::LoaderClosed, PlaybackFailureDetail::WorkerClosed);
                Err(LoadError::Unavailable)
            });
            if guard.token.is_cancelled() {
                return Err(LoadError::Cancelled);
            }
            if data.is_ok() {
                guard.disarm();
            }
            data
        }
        .fuse()
    }


}

fn reap_finished_loaders(
    registry: &Mutex<HashMap<thread::ThreadId, thread::JoinHandle<()>>>,
) -> usize {
    let completed = {
        let mut handles = registry.lock().expect(LOAD_HANDLES_POISON_MSG);
        let ids = handles
            .iter()
            .filter_map(|(id, handle)| handle.is_finished().then_some(*id))
            .collect::<Vec<_>>();
        ids.into_iter()
            .filter_map(|id| handles.remove(&id))
            .collect::<Vec<_>>()
    };
    let count = completed.len();
    for handle in completed {
        let _ = handle.join();
    }
    count
}

impl Drop for PlayerInternal {
    fn drop(&mut self) {
        debug!("drop PlayerInternal[{}]", self.player_id);
        self.load_cancellations.cancel_all();
        // Receiver/guard destruction must precede joining the loader that observes cancellation.
        drop(mem::replace(&mut self.state, PlayerState::Stopped));
        drop(mem::replace(&mut self.preload, PlayerPreload::None));

        let handles: Vec<thread::JoinHandle<()>> = {
            // waiting for the thread while holding the mutex would result in a deadlock
            let mut load_handles = self.load_handles.lock().expect(LOAD_HANDLES_POISON_MSG);

            load_handles
                .drain()
                .map(|(_thread_id, handle)| handle)
                .collect()
        };

        for handle in handles {
            let _ = handle.join();
        }
    }
}

impl fmt::Debug for PlayerCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlayerCommand::Load {
                track_id,
                play,
                position_ms,
                ..
            } => f
                .debug_tuple("Load")
                .field(&track_id)
                .field(&play)
                .field(&position_ms)
                .finish(),
            PlayerCommand::Preload { track_id } => {
                f.debug_tuple("Preload").field(&track_id).finish()
            }
            PlayerCommand::Play => f.debug_tuple("Play").finish(),
            PlayerCommand::Pause => f.debug_tuple("Pause").finish(),
            PlayerCommand::Stop => f.debug_tuple("Stop").finish(),
            PlayerCommand::StopWithCompletion(_) => f.debug_tuple("StopWithCompletion").finish(),
            PlayerCommand::FixtureSinkPacket(_, _) => f.debug_tuple("GeneratedSinkFixture").finish(),
            PlayerCommand::FixtureDecoder(_, _, _) => f.debug_tuple("GeneratedDecoderFixture").finish(),
            PlayerCommand::FixtureReuseDecoder(_, _) => f.debug_tuple("GeneratedDecoderReuseFixture").finish(),
            PlayerCommand::FixtureStrictOgg(_, _, _, _, _, _, _) => f.debug_tuple("GeneratedStrictOggFixture").finish(),
            PlayerCommand::FixtureReuseStrictOgg(_, _, _) => f.debug_tuple("GeneratedStrictOggReuseFixture").finish(),
            PlayerCommand::Seek(position) => f.debug_tuple("Seek").field(&position).finish(),
            PlayerCommand::SetSession(_) => f.debug_tuple("SetSession").finish(),
            PlayerCommand::AddEventSender(_) => f.debug_tuple("AddEventSender").finish(),
            PlayerCommand::SetEventCallback(_) => f.debug_tuple("SetEventCallback").finish(),
            PlayerCommand::SetSinkEventCallback(_) => {
                f.debug_tuple("SetSinkEventCallback").finish()
            }
            PlayerCommand::EmitVolumeChangedEvent(volume) => f
                .debug_tuple("EmitVolumeChangedEvent")
                .field(&volume)
                .finish(),
            PlayerCommand::SetAutoNormaliseAsAlbum(setting) => f
                .debug_tuple("SetAutoNormaliseAsAlbum")
                .field(&setting)
                .finish(),
            PlayerCommand::EmitFilterExplicitContentChangedEvent(filter) => f
                .debug_tuple("EmitFilterExplicitContentChangedEvent")
                .field(&filter)
                .finish(),
            PlayerCommand::EmitSessionConnectedEvent {
                connection_id,
                user_name,
            } => f
                .debug_tuple("EmitSessionConnectedEvent")
                .field(&connection_id)
                .field(&user_name)
                .finish(),
            PlayerCommand::EmitSessionDisconnectedEvent {
                connection_id,
                user_name,
            } => f
                .debug_tuple("EmitSessionDisconnectedEvent")
                .field(&connection_id)
                .field(&user_name)
                .finish(),
            PlayerCommand::EmitSessionClientChangedEvent {
                client_id,
                client_name,
                client_brand_name,
                client_model_name,
            } => f
                .debug_tuple("EmitSessionClientChangedEvent")
                .field(&client_id)
                .field(&client_name)
                .field(&client_brand_name)
                .field(&client_model_name)
                .finish(),
            PlayerCommand::EmitShuffleChangedEvent(shuffle) => f
                .debug_tuple("EmitShuffleChangedEvent")
                .field(&shuffle)
                .finish(),
            PlayerCommand::EmitRepeatChangedEvent { context, track } => f
                .debug_tuple("EmitRepeatChangedEvent")
                .field(&context)
                .field(&track)
                .finish(),
            PlayerCommand::EmitAutoPlayChangedEvent(auto_play) => f
                .debug_tuple("EmitAutoPlayChangedEvent")
                .field(&auto_play)
                .finish(),
        }
    }
}

impl fmt::Debug for PlayerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use PlayerState::*;
        match self {
            Stopped => f.debug_struct("Stopped").finish(),
            Loading {
                track_id,
                play_request_id,
                ..
            } => f
                .debug_struct("Loading")
                .field("track_id", &track_id)
                .field("play_request_id", &play_request_id)
                .finish(),
            Paused {
                track_id,
                play_request_id,
                ..
            } => f
                .debug_struct("Paused")
                .field("track_id", &track_id)
                .field("play_request_id", &play_request_id)
                .finish(),
            Playing {
                track_id,
                play_request_id,
                ..
            } => f
                .debug_struct("Playing")
                .field("track_id", &track_id)
                .field("play_request_id", &play_request_id)
                .finish(),
            EndOfTrack {
                track_id,
                play_request_id,
                ..
            } => f
                .debug_struct("EndOfTrack")
                .field("track_id", &track_id)
                .field("play_request_id", &play_request_id)
                .finish(),
            Invalid => f.debug_struct("Invalid").finish(),
        }
    }
}

struct Subfile<T: Read + Seek> {
    stream: T,
    offset: u64,
    length: u64,
    position: u64,
}

impl<T: Read + Seek> Subfile<T> {
    pub fn new(mut stream: T, offset: u64, length: u64) -> Result<Subfile<T>, io::Error> {
        let length=length.checked_sub(offset).ok_or_else(Self::invalid_position)?;
        if stream.seek(SeekFrom::Start(offset))? != offset {
            return Err(Self::invalid_position());
        }

        Ok(Subfile {
            stream,
            offset,
            length,
            position:0,
        })
    }

    fn invalid_position()->io::Error {
        io::Error::new(io::ErrorKind::InvalidInput,"invalid logical audio position")
    }

    fn add_signed(base:u64,delta:i64)->Option<u64> {
        if delta>=0 {base.checked_add(delta as u64)} else {base.checked_sub(delta.unsigned_abs())}
    }
}

impl<T: Read + Seek> Read for Subfile<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // Keep the underlying EOF visible: byte_len is advisory, so limiting reads here
        // would conceal trailing bytes from the strict reader's physical-EOF check.
        let read=self.stream.read(buf)?;
        self.position=self.position.checked_add(read as u64).ok_or_else(Self::invalid_position)?;
        Ok(read)
    }
}

impl<T: Read + Seek> Seek for Subfile<T> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let logical=match pos {
            SeekFrom::Start(position)=>Some(position),
            SeekFrom::Current(delta)=>Self::add_signed(self.position,delta),
            SeekFrom::End(delta)=>Self::add_signed(self.length,delta),
        }.filter(|position|*position<=self.length).ok_or_else(Self::invalid_position)?;
        let physical=self.offset.checked_add(logical).ok_or_else(Self::invalid_position)?;
        if self.stream.seek(SeekFrom::Start(physical))? != physical {
            return Err(Self::invalid_position());
        }
        self.position=logical;
        Ok(logical)
    }
}

impl<R> MediaSource for Subfile<R>
where
    R: Read + Seek + Send + Sync,
{
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.length)
    }
}

fn subfile_fixture_checks()->Result<u32,()> {
    let mut checks=0;
    let mut check=|condition:bool|->Result<(),()> {
        if !condition {return Err(());} checks+=1;Ok(())
    };
    let mut source=Subfile::new(io::Cursor::new((0u8..10).collect::<Vec<_>>()),3,10).map_err(|_|())?;
    check(source.byte_len()==Some(7))?;
    let mut two=[0u8;2];
    check(source.read(&mut two).map_err(|_|())?==2 && two==[3,4])?;
    check(source.seek(SeekFrom::Current(-1)).map_err(|_|())?==1)?;
    check(source.seek(SeekFrom::End(-1)).map_err(|_|())?==6)?;
    let mut one=[0u8;1];
    check(source.read(&mut one).map_err(|_|())?==1 && one==[9])?;
    check(source.seek(SeekFrom::Start(0)).map_err(|_|())?==0)?;
    check(source.seek(SeekFrom::Current(-1)).is_err())?;
    check(source.seek(SeekFrom::End(1)).is_err())?;
    check(source.seek(SeekFrom::Start(8)).is_err())?;
    check(source.seek(SeekFrom::Current(i64::MIN)).is_err())?;
    check(Subfile::new(io::Cursor::new(vec![0u8;10]),11,10).is_err())?;
    let mut trailing=Subfile::new(io::Cursor::new(vec![0u8,0,0,7,8,9,10]),3,6).map_err(|_|())?;
    check(trailing.byte_len()==Some(3))?;
    let mut four=[0u8;4];
    check(trailing.read(&mut four).map_err(|_|())?==4 && four==[7,8,9,10])?;
    struct WrongSeek(io::Cursor<Vec<u8>>);
    impl Read for WrongSeek {fn read(&mut self,b:&mut[u8])->io::Result<usize>{self.0.read(b)}}
    impl Seek for WrongSeek {fn seek(&mut self,p:SeekFrom)->io::Result<u64>{Ok(self.0.seek(p)?+1)}}
    check(Subfile::new(WrongSeek(io::Cursor::new(vec![0;10])),3,10).is_err())?;
    Ok(checks)
}

/// Host-only pure source-span checks; no encoded/audio files or IPC are opened.
pub fn strict_subfile_fixture_checks()->Result<u32,Error> {
    if !fixture_decoder_host_guard() {return Err(Error::internal("strict_subfile_fixture_failed"));}
    subfile_fixture_checks().map_err(|_|Error::internal("strict_subfile_fixture_failed"))
}

fn terminal_sink_action(sink:&mut dyn Sink,natural_eof:bool)->SinkResult<()> {
    if natural_eof {sink.finish()} else {sink.stop()}
}

/// Credential-free fixture of the actual terminal dispatch and default Sink API.
pub fn eos_finish_dispatch_fixture_checks()->Result<u32,()> {
    if !fixture_decoder_host_guard() {return Err(());}
    #[derive(Default)]
    struct StopOnly(u32);
    impl Sink for StopOnly {
        fn stop(&mut self)->SinkResult<()> {self.0+=1;Ok(())}
        fn write(&mut self,_:AudioPacket,_:&mut Converter)->SinkResult<()> {Ok(())}
    }
    #[derive(Default)]
    struct Explicit {stops:u32,finishes:u32}
    impl Sink for Explicit {
        fn stop(&mut self)->SinkResult<()> {self.stops+=1;Ok(())}
        fn finish(&mut self)->SinkResult<()> {self.finishes+=1;Ok(())}
        fn write(&mut self,_:AudioPacket,_:&mut Converter)->SinkResult<()> {Ok(())}
    }
    let mut default=StopOnly::default();terminal_sink_action(&mut default,true).map_err(|_|())?;
    let mut explicit=Explicit::default();terminal_sink_action(&mut explicit,false).map_err(|_|())?;
    terminal_sink_action(&mut explicit,true).map_err(|_|())?;
    if default.0!=1 || explicit.stops!=1 || explicit.finishes!=1 {return Err(());}
    Ok(3)
}

#[cfg(test)]
mod stream_seek;

#[cfg(test)]
mod native_envelope_tests {
    #[test]
    fn native_envelope_selection_requires_keyed_streaming_vorbis() {
        let scope = super::native_spotify_envelope_scope;
        assert!(scope(true, true, true, 167, 168));
        assert!(scope(true, true, true, 167, u64::MAX));
        // Cached/local variant, keyless stream, non-Vorbis and wrong prefix stay Exact.
        assert!(!scope(false, true, true, 167, 168));
        assert!(!scope(true, false, true, 167, 168));
        assert!(!scope(true, true, false, 167, 168));
        assert!(!scope(true, true, true, 0, 168));
        assert!(!scope(true, true, true, 166, 168));
        assert!(!scope(true, true, true, 167, 167));
        assert!(!scope(true, true, true, 167, 166));
    }
}

#[cfg(test)]
mod tests {
    use super::{LoadError, PlayerEvent, PlayerTrackLoader};
    use crate::core::{Error, SpotifyUri, audio_key::AudioKeyError};

    #[test]
    fn prepared_spool_requires_matching_file_before_transfer() {
        let file_id=crate::core::FileId([1;20]);
        for (expected,present,success) in [
            (file_id,true,true),(crate::core::FileId([2;20]),true,false),(file_id,false,false),
        ] {
            let token=super::LoadCancellation::new();
            let spool=super::PreparedSpool {file_id,
                file:if present {Some(super::AudioFile::Cached(std::fs::File::open("/dev/null").unwrap()))}else{None},
                cancellation:token.clone(),transferred:false};
            assert_eq!(spool.take_for(expected).is_ok(),success);
            assert_eq!(token.is_cancelled(),!success);
        }
    }

    fn prepared_track() -> (SpotifyUri, SpotifyUri, super::AudioFileFormat, crate::core::FileId, super::AudioItem) {
        let requested=SpotifyUri::from_uri("spotify:track:0000000000000000000001").unwrap();
        let source=SpotifyUri::from_uri("spotify:track:0000000000000000000002").unwrap();
        let format=super::AudioFileFormat::OGG_VORBIS_96;
        let file=crate::core::FileId([2;20]);
        let item=super::AudioItem {
            track_id:source.clone(),uri:source.to_uri().unwrap(),
            files:super::AudioFiles([(format,file)].into_iter().collect()),
            name:"synthetic".into(),covers:vec![],language:vec![],duration_ms:1000,
            is_explicit:false,availability:Ok(()),alternatives:None,
            unique_fields:super::UniqueFields::Track {
                artists:librespot_metadata::artist::ArtistsWithRole(vec![]),album:"synthetic".into(),
                album_artists:vec![],popularity:0,number:1,disc_number:1,
            },
        };
        (requested, source, format, file, item)
    }

    #[tokio::test(flavor = "current_thread")]
    async fn finished_stream_releases_source_before_stop_and_can_replay() {
        use crate::{audio_backend::{Sink, SinkResult}, convert::Converter, decoder::AudioPacket, mixer::NoOpVolume};
        use std::{sync::Arc, time::Duration};

        struct Discard;
        impl Sink for Discard {
            fn write(&mut self, _: AudioPacket, _: &mut Converter) -> SinkResult<()> { Ok(()) }
        }

        let session = super::Session::new(Default::default(), None);
        let player = super::Player::new(Default::default(), session.clone(), Box::new(NoOpVolume),
            || Box::new(Discard)).unwrap();
        let mut events = player.get_player_event_channel();
        let raw = include_bytes!("../../../fixtures/highpacket.ogg");
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut previous = None;
            for damaged in [false, true, false] {
                let (_, track, _, _, item) = prepared_track();
                let source = super::FixtureSeekSource::default();
                let mut bytes = raw.to_vec();
                if damaged { bytes.pop(); }
                player.fixture_strict_ogg_controlled(item, bytes, raw.len() as u64, 0, true, source.clone())
                    .await.unwrap().unwrap();
                assert!(!source.cancelled());
                assert!(Arc::strong_count(&source.reads) > 1);
                // A successor registers its token before the command reaches the player.
                let successor = super::LoadCancellation::new();
                player.load_cancellations.register(&successor);
                player.play();
                let id = loop {
                    if let PlayerEvent::TrackTerminated {
                        track_id, play_request_id, reason, sink_stopped, structural_evidence,
                    } = events.recv().await.unwrap() {
                        assert_eq!(track_id, track);
                        assert_ne!(previous, Some(play_request_id));
                        assert!(sink_stopped);
                        assert_eq!(reason == super::TerminalReason::DecoderExhausted, !damaged);
                        assert_eq!(structural_evidence.is_some_and(|p| p.complete_for(play_request_id)), !damaged);
                        break play_request_id;
                    }
                };
                // The decoder owns the only other reference to this source.
                assert_eq!(Arc::strong_count(&source.reads), 1);
                assert!(source.cancelled());
                assert!(!successor.is_cancelled());
                previous = Some(id);
            }
            player.stop_with_completion().await.unwrap().unwrap();
            assert!(matches!(events.recv().await.unwrap(), PlayerEvent::Stopped {
                track_id, play_request_id,
            } if track_id == prepared_track().1 && Some(play_request_id) == previous));
        }).await.unwrap();
        Arc::try_unwrap(player).ok().unwrap().into_shutdown_handle().unwrap().join().unwrap();
        session.shutdown();
    }

    mod pressure { include!("../../../fixtures/thread_limit.rs"); }

    #[tokio::test(flavor = "current_thread")]
    async fn refused_loader_cancels_reserved_spool_and_reports_failure() {
        use crate::{audio_backend::{Sink, SinkResult}, convert::Converter, decoder::AudioPacket, mixer::NoOpVolume};
        use std::time::Duration;

        struct NoOutput;
        impl Sink for NoOutput {
            fn write(&mut self, _: AudioPacket, _: &mut Converter) -> SinkResult<()> {
                panic!("refused load must not emit PCM");
            }
        }

        if std::env::var_os("DISC_TEST_THREAD_LIMIT").is_none() { return; }
        let session = super::Session::new(Default::default(), None);
        let player = super::Player::new(Default::default(), session.clone(), Box::new(NoOpVolume),
            || Box::new(NoOutput)).unwrap();
        let mut events = player.get_player_event_channel();
        let _occupied = pressure::Occupied::fill();
        let (requested, source, format, file, item) = prepared_track();
        let token = super::LoadCancellation::new();
        let spool = super::PreparedSpool {
            file_id: file,
            file: Some(super::AudioFile::Cached(std::fs::File::open("/dev/null").unwrap())),
            cancellation: token.clone(),
            transferred: false,
        };
        player.load_prepared(super::PreparedAudio {
            requested, item, format, file, key: crate::core::audio_key::AudioKey([7; 16]), spool: Some(spool),
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            let mut loading = None;
            loop {
                match events.recv().await.unwrap() {
                    PlayerEvent::Loading { play_request_id, .. } => loading = Some(play_request_id),
                    PlayerEvent::Unavailable { play_request_id, track_id } => {
                        assert_eq!(Some(play_request_id), loading);
                        assert_eq!(track_id, source);
                        break;
                    }
                    PlayerEvent::Playing { .. } | PlayerEvent::EndOfTrack { .. } => panic!("unexpected playback"),
                    _ => {}
                }
            }
            assert!(token.is_cancelled());
            player.stop_with_completion().await.unwrap().unwrap();
        }).await.unwrap();
        assert!(!session.is_invalid());
        let owner = std::sync::Arc::try_unwrap(player).ok().unwrap();
        owner.into_shutdown_handle().unwrap().join().unwrap();
        session.shutdown();
    }

    #[test]
    fn prepared_load_keeps_source_asset_and_registers_cancellation_before_dispatch() {
        let (requested, source, format, file, item) = prepared_track();
        let (sender,mut receiver)=tokio::sync::mpsc::unbounded_channel();
        let player=super::Player {commands:Some(sender),thread_handle:None,
            load_cancellations:std::sync::Arc::new(super::LoadCancellations::default())};
        let token=super::LoadCancellation::new();
        let spool=super::PreparedSpool {file_id:file,file:None,cancellation:token.clone(),transferred:false};
        player.load_prepared(super::PreparedAudio {requested:requested.clone(),item,format,file,
            key:crate::core::audio_key::AudioKey([7;16]),spool:Some(spool)});
        player.stop();
        let super::PlayerCommand::Load {cancellation,prepared:Some(p),track_id,..}=receiver.try_recv().unwrap() else {panic!("missing prepared load");};
        assert!(cancellation.is_cancelled() && token.is_cancelled());assert_eq!(track_id,source);
        assert_eq!(p.requested,requested);assert_eq!(p.item.track_id,source);
        assert_eq!(p.format,format);assert_eq!(p.file,file);assert_eq!(p.key.0,[7;16]);
        assert!(matches!(receiver.try_recv(),Ok(super::PlayerCommand::Stop)));
    }

    #[test]
    fn layout_diagnostic_keeps_trailing_byte_refusal() {
        let raw = include_bytes!("../../../fixtures/highpacket.ogg");
        let mut bytes = raw.to_vec();
        bytes.push(0);
        let source = symphonia::core::io::MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
        let options = symphonia::core::formats::FormatOptions {enable_gapless:true,..Default::default()};
        let mut reader = symphonia_format_ogg::StrictOggReader::try_new(source, &options, 1, Default::default()).unwrap();
        let failure = loop {
            match reader.next_packet() {
                Ok(Some(_)) => (),
                result => break result,
            }
        };
        assert!(matches!(failure, Err(symphonia_format_ogg::StrictFailure::UnsupportedLayout)));
        assert_eq!(reader.layout_diagnostic(), Some((3, false, true, true, raw.len() as u64, raw.len() as u64 + 1)));
        assert!(!reader.witness().structurally_complete && !reader.witness().eos_observed);
    }

    #[test]
    fn playback_failure_diagnostic_keeps_codes_without_private_text() {
        use super::{PlaybackFailureDetail as Detail, PlaybackFailureSite as Site, playback_failure_line};
        let marker = "private_track_cookie_\"\\\n";
        let core = Error::unavailable(marker);
        let io = std::io::Error::new(std::io::ErrorKind::InvalidData, marker);
        let decoder = super::DecoderError::SymphoniaDecoder(marker.into());
        for detail in [Detail::Core(&core), Detail::Io(&io), Detail::Decoder(&decoder),
            Detail::Unavailable, Detail::Sink, Detail::WorkerClosed,
            Detail::Terminal(super::TerminalReason::ReadFailure)] {
            let line = playback_failure_line(Site::MediaOpen, detail);
            assert!(line.len() <= 256 && line.ends_with('\n') && !line.contains("private_track_cookie"));
            assert!(!line.contains("track_id") && !line.contains("play_request_id") && !line.contains("url"));
        }
        let io = std::io::Error::from_raw_os_error(27);
        let core: Error = io.into();
        let line = playback_failure_line(Site::MediaOpen, Detail::Core(&core));
        assert!(line.contains("\"io_errno\":27") && line.contains(&format!("\"code\":{}", core.kind as i32)));
        let line = playback_failure_line(Site::DecoderOpen, Detail::Decoder(&decoder));
        assert!(line.contains(&format!("\"code\":{}", decoder.terminal_code())));
    }

    #[test]
    fn terminal_diagnostic_preserves_category_without_private_error_text() {
        let marker = "private_track_cookie_\"\\\n";
        for error in [super::DecoderError::SymphoniaDecoder(marker.into()), super::DecoderError::PassthroughDecoder(marker.into())] {
            let line = super::terminal_diagnostic_line(super::TerminalReason::ReadFailure, Some(&error), super::DecoderTerminalDiagnostic::default());
            assert!(line.len() <= 2048 && line.ends_with('\n') && !line.contains("private_track_cookie")
                && !line.contains("play_request_id") && !line.contains("selected_serial") && !line.contains("track_id"));
            assert!(line.contains(&format!("\"packet_error_code\":{}", error.terminal_code())));
        }
    }

    #[test]
    fn logical_subfile_span_and_seek_boundaries() {
        assert_eq!(super::subfile_fixture_checks(),Ok(14));
    }

    #[test]
    fn only_an_explicit_audio_key_rejection_is_terminal() {
        let rejected = Error::unavailable(AudioKeyError::AesKey);
        let timeout = Error::aborted(AudioKeyError::Timeout);

        assert!(PlayerTrackLoader::is_audio_key_unavailable(&rejected));
        assert!(!PlayerTrackLoader::is_audio_key_unavailable(&timeout));
        assert_eq!(
            LoadError::after_decoder_failure(true),
            LoadError::AudioKeyUnavailable
        );
        assert_eq!(
            LoadError::after_decoder_failure(false),
            LoadError::Unavailable
        );
    }

    #[test]
    fn audio_key_event_keeps_its_play_request_id() {
        let event = PlayerEvent::AudioKeyUnavailable {
            play_request_id: 42,
            track_id: SpotifyUri::from_uri("spotify:track:14XWXWv5FoCbFzLksawpEe").unwrap(),
        };

        assert_eq!(event.get_play_request_id(), Some(42));
    }
}

/// Pure preservation checks for the existing key-unavailable fallback classification.
pub fn audio_key_fixture_checks() -> Result<u32, Error> {
    for reason in [TerminalReason::DecoderExhausted, TerminalReason::ExplicitSkip,
        TerminalReason::ReadFailure, TerminalReason::DecodeFailure, TerminalReason::SampleFailure,
        TerminalReason::SinkFailure, TerminalReason::SinkStopFailure] {
        let line = playback_failure_line(PlaybackFailureSite::Terminal, PlaybackFailureDetail::Terminal(reason));
        let normal = matches!(reason, TerminalReason::DecoderExhausted | TerminalReason::ExplicitSkip);
        if line.contains("disc_playback_end_v1") != normal || line.contains("disc_playback_failure_v1") == normal {
            return Err(Error::internal("playback_end_fixture_failed"));
        }
    }

    let mut checks = 7;
    for (error, expected) in [
        (AudioKeyError::AesKey.into(), true),
        (AudioKeyError::Refused(0).into(), true),
        (AudioKeyError::Refused(2).into(), true),
        (AudioKeyError::Refused(u16::MAX).into(), true),
        (AudioKeyError::Timeout.into(), false),
        (AudioKeyError::Channel.into(), false),
        (AudioKeyError::Packet(0xff).into(), false),
        (AudioKeyError::Sequence(u32::MAX).into(), false),
        (Error::unavailable("synthetic_private_marker"), false),
    ] {
        if PlayerTrackLoader::is_audio_key_unavailable(&error) != expected {
            return Err(Error::internal("audio_key_player_fixture_failed"));
        }
        checks += 1;
    }
    Ok(checks)
}

/// Network-free cancellation ownership checks, including never-polled receiver guards.
pub async fn cancellation_fixture_checks() -> Result<u32, Error> {
    fn check(value: bool, checks: &mut u32) -> Result<(), Error> {
        if !value {
            return Err(Error::internal("player_cancellation_fixture_failed"));
        }
        *checks += 1;
        Ok(())
    }
    let mut checks = 0;
    // A preflight dropped before dispatch must retire its fetch; transferring
    // it to the loader must preserve the same cancellation token.
    let token = LoadCancellation::new();
    let file_id = crate::core::FileId([1;20]);
    drop(PreparedSpool {file_id,file:None,cancellation:token.clone(),transferred:false});
    check(token.is_cancelled(), &mut checks)?;
    let token = LoadCancellation::new();
    let spool = PreparedSpool {file_id,file:Some(AudioFile::Cached(std::fs::File::open("/dev/null")?)),
        cancellation:token.clone(),transferred:false};
    let file=spool.take_for(file_id);
    check(!token.is_cancelled() && file.is_ok(), &mut checks)?;
    token.cancel();
    for (expected, present) in [(crate::core::FileId([2;20]),true),(file_id,false)] {
        let token=LoadCancellation::new();
        let spool=PreparedSpool {file_id,
            file:if present {Some(AudioFile::Cached(std::fs::File::open("/dev/null")?))}else{None},
            cancellation:token.clone(),transferred:false};
        check(spool.take_for(expected).is_err() && token.is_cancelled(), &mut checks)?;
    }
    let workers = Mutex::new(HashMap::new());
    for _ in 0..8 {
        let worker = thread::spawn(|| {});
        while !worker.is_finished() {
            thread::yield_now();
        }
        workers.lock().unwrap().insert(worker.thread().id(), worker);
        check(reap_finished_loaders(&workers) == 1, &mut checks)?;
        check(workers.lock().unwrap().is_empty(), &mut checks)?;
    }
    check(reap_finished_loaders(&workers) == 0, &mut checks)?;
    for _ in 0..8 {
        // Hold the command receiver undrained so registration cannot depend on
        // the native thread. Invoke actual public enqueue APIs, then inspect.
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let player = Player {
            commands: Some(sender),
            thread_handle: None,
            load_cancellations: Arc::new(LoadCancellations::default()),
        };
        player.load(
            SpotifyUri::from_uri("spotify:track:14XWXWv5FoCbFzLksawpEe")?,
            true,
            0,
        );
        player.stop();
        let PlayerCommand::Load { cancellation, .. } = receiver
            .try_recv()
            .map_err(|_| Error::internal("queued_load_fixture_failed"))?
        else {
            return Err(Error::internal("queued_load_fixture_failed"));
        };
        check(cancellation.is_cancelled(), &mut checks)?;
        check(
            matches!(receiver.try_recv(), Ok(PlayerCommand::Stop)),
            &mut checks,
        )?;
        drop(player);
        let token = LoadCancellation::new();
        let guard = LoadCancelGuard::new(token.clone());
        let unpolled = async move {
            let _owned = guard;
            future::pending::<()>().await;
        };
        drop(unpolled);
        check(token.is_cancelled(), &mut checks)?;
        let registry = LoadCancellations::default();
        let token = LoadCancellation::new();
        let weak = token.downgrade();
        registry.register(&token);
        registry.set_current(&token);
        check(!registry.current_cancelled(), &mut checks)?;
        registry.cancel_all();
        check(registry.current_cancelled(), &mut checks)?;
        drop(token);
        check(weak.upgrade().is_none(), &mut checks)?;
        let fresh = LoadCancellation::new();
        registry.register(&fresh);
        registry.set_current(&fresh);
        check(!registry.current_cancelled(), &mut checks)?;
        check(registry.tokens.lock().unwrap().len() == 1, &mut checks)?;
        let mut accepted = LoadCancelGuard::new(fresh.clone());
        accepted.disarm();
        drop(accepted);
        check(!fresh.is_cancelled(), &mut checks)?;
        registry.cancel_all();
        check(fresh.is_cancelled(), &mut checks)?;
    }
    Ok(checks)
}
