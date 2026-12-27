//! Playback preflight, track selection and host-only decode probes.
use crate::{Cancellation, Failure, Result, bounded};
use librespot_core::{FileId, Session, SpotifyId, SpotifyUri};
use librespot_metadata::audio::{AudioFileFormat, AudioItem};
use librespot_playback::config::Bitrate;
#[cfg(any(test, feature = "qualification"))]
use librespot_metadata::audio::{AudioFiles, UniqueFields};
#[cfg(any(test, feature = "qualification"))]
use librespot_playback::{
    audio_backend::{Sink, SinkError, SinkResult},
    config::PlayerConfig,
    convert::Converter,
    decoder::AudioPacket,
    mixer::NoOpVolume,
    player::{Player, PlayerEvent},
};
use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
#[cfg(any(test, feature = "qualification"))]
use std::sync::Arc;
#[cfg(any(test, feature = "qualification"))]
use zeroize::Zeroize;

#[derive(Clone, Copy, PartialEq, Eq)]
struct MetadataDiagnostic {
    cause: &'static str,
    kind: i32,
    http_status: u16,
}

fn classify_metadata(error: &librespot_core::Error) -> MetadataDiagnostic {
    let kind = match error.kind as i32 {
        value @ 0..=32 => value,
        _ => 2,
    };
    let mut diagnostic = MetadataDiagnostic {
        cause: "other_core_error",
        kind,
        http_status: 0,
    };
    if let Some(librespot_core::http_client::HttpClientError::StatusCode(status)) =
        error.error.downcast_ref()
    {
        diagnostic.cause = "http_status";
        if (100..=599).contains(&status.as_u16()) {
            diagnostic.http_status = status.as_u16();
        }
    } else if let Some(metadata) = error
        .error
        .downcast_ref::<librespot_metadata::MetadataError>()
    {
        diagnostic.cause = match metadata {
            librespot_metadata::MetadataError::InvalidDuration(_) => "invalid_duration",
            librespot_metadata::MetadataError::ExplicitContentFiltered => "explicit_filtered",
            librespot_metadata::MetadataError::Empty => "empty_metadata",
            librespot_metadata::MetadataError::NonPlayable => "nonplayable_metadata",
        };
    }
    diagnostic
}

fn diagnostic_event(diagnostic: MetadataDiagnostic) -> serde_json::Value {
    serde_json::json!({"event":"qualification_metadata_diagnostic","cause":diagnostic.cause,
        "kind":diagnostic.kind,"http_status":diagnostic.http_status})
}

fn metadata_failure(error: librespot_core::Error) -> Failure {
    // Typed inspection only: never format the error, its source chain, or payload.
    librespot_core::disc_println!("{}", diagnostic_event(classify_metadata(&error)));
    Failure::core("metadata", error)
}

fn local_metadata_failure(cause: &'static str, kind: i32) -> Failure {
    librespot_core::disc_println!(
        "{}",
        diagnostic_event(MetadataDiagnostic {
            cause,
            kind,
            http_status: 0
        })
    );
    Failure::new("metadata", kind)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct AudioKeyDiagnostic {
    cause: &'static str,
    kind: i32,
    refusal_code_received: bool,
    refusal_code: u16,
}

fn classify_audio_key(error: &librespot_core::Error) -> AudioKeyDiagnostic {
    use librespot_core::audio_key::AudioKeyError;
    let mut out = AudioKeyDiagnostic {
        cause: "other_core_error",
        kind: match error.kind as i32 {
            value @ 0..=32 => value,
            _ => 2,
        },
        refusal_code_received: false,
        refusal_code: 0,
    };
    if let Some(key_error) = error.error.downcast_ref::<AudioKeyError>() {
        out.cause = match key_error {
            AudioKeyError::Refused(code) => {
                out.refusal_code_received = true;
                out.refusal_code = *code;
                "ap_refused"
            }
            AudioKeyError::AesKey => "legacy_refused",
            AudioKeyError::Timeout => "timeout",
            AudioKeyError::Channel => "channel",
            AudioKeyError::Packet(_) => "unexpected_packet",
            AudioKeyError::Sequence(_) => "sequence",
        };
    } else if error
        .error
        .downcast_ref::<tokio::sync::oneshot::error::RecvError>()
        .is_some()
    {
        // Preserve the existing core conversion's Internal(13) kind for dropped request channels.
        out.cause = "channel";
    }
    out
}

fn audio_key_diagnostic_event(diagnostic: AudioKeyDiagnostic) -> serde_json::Value {
    serde_json::json!({"event":"qualification_audio_key_diagnostic","cause":diagnostic.cause,
        "kind":diagnostic.kind,"refusal_code_received":diagnostic.refusal_code_received,
        "refusal_code":diagnostic.refusal_code})
}

fn audio_key_failure(error: librespot_core::Error) -> Failure {
    librespot_core::disc_println!("{}", audio_key_diagnostic_event(classify_audio_key(&error)));
    Failure::core("audio_key", error)
}

#[cfg(any(test, feature = "qualification"))]
pub const TRACK: &str = "spotify:track:14XWXWv5FoCbFzLksawpEe";
#[cfg(any(test, feature = "qualification"))]
pub const SAMPLE_RATE: u64 = 44100;
#[cfg(any(test, feature = "qualification"))]
pub const CHANNELS: u64 = 2;
#[cfg(any(test, feature = "qualification"))]
pub const MAX_SAMPLES: u64 = SAMPLE_RATE * CHANNELS * 8;
#[cfg(any(test, feature = "qualification"))]
const MIN_SAMPLES: u64 = SAMPLE_RATE * CHANNELS;

#[cfg(any(test, feature = "qualification"))]
#[derive(Clone)]
pub struct State {
    pub metadata_accepted: bool,
    pub audio_key_accepted: bool,
    pub track_changed_matched: bool,
    pub playing_matched: bool,
    pub pcm_started: bool,
    pub pcm_finite: bool,
    pub pcm_samples: u64,
    pub pcm_nonzero_samples: u64,
    first_output: Option<Instant>,
    capped: bool,
    failure: Option<i32>,
}
#[cfg(any(test, feature = "qualification"))]
impl Default for State {
    fn default() -> Self {
        Self {
            metadata_accepted: false,
            audio_key_accepted: false,
            track_changed_matched: false,
            playing_matched: false,
            pcm_started: false,
            pcm_finite: true,
            pcm_samples: 0,
            pcm_nonzero_samples: 0,
            first_output: None,
            capped: false,
            failure: None,
        }
    }
}
#[cfg(any(test, feature = "qualification"))]
impl State {
    pub fn pcm_qualified(&self) -> bool {
        self.metadata_accepted
            && self.audio_key_accepted
            && self.track_changed_matched
            && self.playing_matched
            && self.pcm_started
            && self.pcm_finite
            && self.pcm_samples >= MIN_SAMPLES
            && self.pcm_samples <= MAX_SAMPLES
            && self.pcm_samples % CHANNELS == 0
            && self.pcm_nonzero_samples > 0
            && self.failure.is_none()
    }
}
#[cfg(any(test, feature = "qualification"))]
pub type Shared = Arc<Mutex<State>>;
#[cfg(any(test, feature = "qualification"))]
pub fn snapshot(state: &Shared) -> State {
    state
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

#[cfg(any(test, feature = "qualification"))]
struct CountSink {
    state: Shared,
}
#[cfg(any(test, feature = "qualification"))]
impl Sink for CountSink {
    fn start(&mut self) -> SinkResult<()> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .pcm_started = true;
        Ok(())
    }
    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let Ok(samples) = packet.samples() else {
            state.failure = Some(3);
            return Err(SinkError::InvalidParams(
                "qualification_pcm_required".into(),
            ));
        };
        if samples.len() % CHANNELS as usize != 0
            || samples.iter().any(|sample| !sample.is_finite())
        {
            state.pcm_finite = false;
            state.failure = Some(3);
            return Err(SinkError::InvalidParams("qualification_pcm_invalid".into()));
        }
        if !state.pcm_started {
            state.failure = Some(9);
            return Err(SinkError::NotConnected(
                "qualification_sink_not_started".into(),
            ));
        }
        if state.capped
            || state
                .first_output
                .is_some_and(|first| first.elapsed() >= Duration::from_secs(8))
        {
            state.capped = true;
            return Err(SinkError::OnWrite("qualification_sample_limit".into()));
        }
        if samples.is_empty() {
            return Ok(());
        }
        state.first_output.get_or_insert_with(Instant::now);
        let accepted = samples
            .len()
            .min((MAX_SAMPLES - state.pcm_samples) as usize);
        for sample in samples.iter().take(accepted) {
            // Dither is disabled in PlayerConfig: silence cannot manufacture a positive sample.
            let pcm = converter.scale(*sample, 0) as i16;
            state.pcm_nonzero_samples += u64::from(pcm != 0);
        }
        state.pcm_samples += accepted as u64;
        state.capped = state.pcm_samples == MAX_SAMPLES;
        Ok(())
    }
}

pub(super) const PREFERRED_BITRATE: Bitrate = Bitrate::Bitrate320;
const OGG_FORMATS: [AudioFileFormat; 3] = [
    AudioFileFormat::OGG_VORBIS_320, AudioFileFormat::OGG_VORBIS_160, AudioFileFormat::OGG_VORBIS_96,
];

pub(super) fn select_file(item: &AudioItem) -> Option<FileId> {
    // Match the frozen Player's Bitrate320 ordering, including MP3 for the
    // qualification probe. Live preflight only admits the Ogg formats.
    let [high, normal, low] = OGG_FORMATS;
    [
        high,
        AudioFileFormat::MP3_320,
        AudioFileFormat::MP3_256,
        normal,
        AudioFileFormat::MP3_160,
        low,
        AudioFileFormat::MP3_96,
    ]
    .iter()
    .find_map(|format| item.files.get(format).copied())
}

#[cfg(any(test, feature = "qualification"))]
fn observe(event: &PlayerEvent, expected: &SpotifyUri, file: FileId, state: &Shared) {
    let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
    match event {
        PlayerEvent::TrackChanged { audio_item } => {
            if audio_item.track_id == *expected
                && expected.to_uri().ok().as_deref() == Some(audio_item.uri.as_str())
                && audio_item.availability.is_ok()
                && select_file(&audio_item) == Some(file)
            {
                state.track_changed_matched = true;
            } else {
                state.failure = Some(9);
            }
        }
        PlayerEvent::Playing { track_id, .. } => {
            if track_id == expected {
                state.playing_matched = true;
            } else {
                state.failure = Some(9);
            }
        }
        PlayerEvent::Unavailable { .. } => state.failure = Some(14),
        PlayerEvent::AudioKeyUnavailable { .. } => state.failure = Some(7),
        _ => {}
    }
}

#[cfg(any(test, feature = "qualification"))]
pub async fn probe(
    session: &Session,
    state: &Shared,
    cancellation: &mut Cancellation,
) -> Result<()> {
    prepare_scratch()?;
    probe_track(session, TRACK, state, cancellation, true).await
}

pub(super) fn prepare_scratch() -> Result<()> {
    librespot_audio::scratch::prepare(Path::new("/scratch"), Path::new("/private"),
        librespot_audio::scratch::RAM_LIMITS).map_err(|_| Failure::new("scratch", 9))
}

#[cfg(any(test, feature = "qualification"))]
pub(super) async fn probe_resident(
    session: &Session,
    uri: &str,
    state: &Shared,
    cancellation: &mut Cancellation,
) -> Result<()> {
    if !crate::catalog::valid_track(uri) {
        return Err(Failure::new("metadata", 3));
    }
    probe_track(session, uri, state, cancellation, false).await
}

// Three Ogg bitrates per identity; only direct provider-declared alternatives, no recursion.
const MAX_ALTERNATIVES: usize = 3;
fn ogg_files(item: &AudioItem) -> Vec<(AudioFileFormat, FileId)> {
    let mut files = Vec::new();
    for format in OGG_FORMATS {
        if let Some(file) = item.files.get(&format) {
            if !files.iter().any(|(_, seen)| seen == file) { files.push((format, *file)); }
        }
    }
    files
}
fn bitrate(format: AudioFileFormat) -> u64 {
    match format { AudioFileFormat::OGG_VORBIS_96 => 96,
        AudioFileFormat::OGG_VORBIS_160 => 160, _ => 320 }
}
fn advisory_bytes(duration_ms: u32, format: AudioFileFormat) -> Option<u64> {
    (1..=86_400_000).contains(&duration_ms).then(|| estimated_spool_bytes(duration_ms, bitrate(format)))
}
fn scratch_refused(bytes: u64, format: AudioFileFormat, error: &std::io::Error) {
    librespot_core::disc_println!("{}", serde_json::json!({"event":"disc_scratch_refused_v1",
        "stage":"advisory","bytes":bytes,"format":bitrate(format),
        "mem_available":librespot_audio::scratch::available_bytes().unwrap_or(0),
        "errno":error.raw_os_error().unwrap_or(0)}));
}
fn estimated_spool_bytes(duration_ms: u32, kbps: u64) -> u64 {
    (u64::from(duration_ms) * kbps * 11).div_ceil(80)
}

fn unavailable_metadata(error: &librespot_core::Error) -> bool {
    matches!(error.error.downcast_ref::<librespot_metadata::MetadataError>(),
        Some(librespot_metadata::MetadataError::InvalidDuration(_)
            | librespot_metadata::MetadataError::ExplicitContentFiltered
            | librespot_metadata::MetadataError::NonPlayable))
}
fn track_unavailable() -> Failure { Failure::new("track_unavailable", 14) }

// Both live requests and offline fixtures use this resolver. Key refusals advance to
// the next asset; transport/protocol/identity errors abort and are never skipped.
#[cfg(test)]
async fn prepare_audio<M, MF, K, KF>(uri: &str, metadata: M, mut key: K)
    -> Result<librespot_playback::player::PreparedAudio>
where
    M: FnMut(SpotifyUri) -> MF, MF: std::future::Future<Output=std::result::Result<AudioItem, librespot_core::Error>>,
    K: FnMut(SpotifyId, FileId) -> KF, KF: std::future::Future<Output=std::result::Result<librespot_core::audio_key::AudioKey, librespot_core::Error>>,
{
    prepare_audio_admitted(uri, metadata, |id, file, _| {
        let request = key(id, file);
        async move { request.await.map_err(CandidateError::Key) }
    }, advisory_admit).await
}
enum CandidateError {
    Key(librespot_core::Error),
    File(librespot_core::Error),
}

async fn prepare_candidate<R, T, SF>(
    key: impl Future<Output=std::result::Result<librespot_core::audio_key::AudioKey, librespot_core::Error>>,
    resolve: impl Future<Output=std::result::Result<R, librespot_core::Error>>,
    open: impl FnOnce(R) -> SF,
)
    -> std::result::Result<(librespot_core::audio_key::AudioKey, T), CandidateError>
where
    SF: Future<Output=std::result::Result<T, librespot_core::Error>>,
{
    // A lookup needs no media request or scratch reservation. Only a key
    // failure short-circuits the join, so a faster lookup error cannot hide
    // a refusal and prevent the next bitrate from being tried.
    let (key, source) = tokio::try_join!(biased; key, async { Ok(resolve.await) })
        .map_err(CandidateError::Key)?;
    let spool = open(source.map_err(CandidateError::File)?).await.map_err(CandidateError::File)?;
    Ok((key, spool))
}
fn advisory_admit(bytes: u64, format: AudioFileFormat) -> std::io::Result<()> {
    let result = librespot_audio::scratch::check_available(bytes);
    if let Err(error) = &result { scratch_refused(bytes, format, error); }
    result
}
async fn prepare_audio_admitted<M, MF, K, KF>(uri: &str, mut metadata: M, mut key: K,
    mut admit: impl FnMut(u64, AudioFileFormat) -> std::io::Result<()>)
    -> Result<librespot_playback::player::PreparedAudio>
where
    M: FnMut(SpotifyUri) -> MF, MF: std::future::Future<Output=std::result::Result<AudioItem, librespot_core::Error>>,
    K: FnMut(SpotifyId, FileId, AudioFileFormat) -> KF, KF: std::future::Future<Output=std::result::Result<librespot_core::audio_key::AudioKey, CandidateError>>,
{
    let expected = SpotifyUri::from_uri(uri).map_err(|_| Failure::new("metadata", 3))?;
    let original = match metadata(expected.clone()).await {
        Ok(item) => item,
        Err(e) if unavailable_metadata(&e) => { metadata_failure(e); return Err(track_unavailable()); },
        Err(e) => return Err(metadata_failure(e)),
    };
    if original.track_id != expected || original.uri != uri {
        return Err(local_metadata_failure("identity_mismatch", 9));
    }
    let mut identities = vec![expected.clone()];
    if let Some(alternatives) = &original.alternatives {
        for alt in &alternatives.0 {
            if identities.len() > MAX_ALTERNATIVES { break; }
            if matches!(alt, SpotifyUri::Track { .. }) && !identities.contains(alt) { identities.push(alt.clone()); }
        }
    }
    let mut scratch_refusal = false;
    for (identity_index, identity) in identities.into_iter().enumerate() {
        let source = if identity_index == 0 { original.clone() } else {
            match metadata(identity.clone()).await {
                Ok(item) => item,
                Err(e) if unavailable_metadata(&e) => { metadata_failure(e); continue; },
                Err(e) => return Err(metadata_failure(e)),
            }
        };
        if source.track_id != identity || identity.to_uri().ok().as_deref() != Some(source.uri.as_str()) {
            return Err(local_metadata_failure("identity_mismatch", 9));
        }
        if source.availability.is_err() {
            librespot_core::disc_println!("{}", serde_json::json!({"event":"disc_audio_alternative_v1","identity":identity_index,
                "outcome":"metadata_restricted"}));
            continue;
        }
        let files = ogg_files(&source);
        if files.is_empty() {
            librespot_core::disc_println!("{}", serde_json::json!({"event":"disc_audio_alternative_v1","identity":identity_index,
                "outcome":"no_supported_file"}));
        }
        let source_id = SpotifyId::try_from(&identity).map_err(|_| Failure::new("metadata", 3))?;
        for (format, file) in files {
            // Check lazily, immediately before this candidate's key request.
            if let Some(bytes) = advisory_bytes(source.duration_ms, format) {
                if admit(bytes, format).is_err() { scratch_refusal = true; continue; }
            }
            let result = key(source_id, file, format).await;
            let outcome = match &result {
                Ok(_) => "key_accepted",
                Err(CandidateError::File(e)) if e.error.downcast_ref::<std::io::Error>().is_some_and(librespot_audio::scratch::is_refusal) => "scratch_refused",
                Err(CandidateError::Key(e)) if classify_audio_key(e).refusal_code_received || classify_audio_key(e).cause == "legacy_refused" => "key_refused",
                Err(CandidateError::Key(_)) => "key_error",
                Err(CandidateError::File(_)) => "file_error",
            };
            librespot_core::disc_println!("{}", serde_json::json!({"event":"disc_audio_alternative_v1","identity":identity_index,
                "format":bitrate(format),
                "outcome":outcome}));
            match result {
                Ok(key) => {
                    // Keep the source's real identity, availability and duration. The
                    // controller binds that source; the queue retains the requested row.
                    let mut item = source.clone();
                    item.files.clear(); item.files.insert(format, file);
                    return Ok(librespot_playback::player::PreparedAudio {requested:expected, item, format, file, key, spool:None});
                },
                Err(_) if outcome == "scratch_refused" => { scratch_refusal = true; },
                Err(CandidateError::Key(e)) if outcome == "key_refused" => { audio_key_failure(e); },
                Err(CandidateError::Key(e)) => return Err(audio_key_failure(e)),
                Err(CandidateError::File(e)) => return Err(Failure::core("audio_file", e)),
            }
        }
    }
    Err(if scratch_refusal { Failure::new("scratch_memory", 14) } else { track_unavailable() })
}

// Select gets one timeout retry before any Load is enqueued. The enclosing
// track_prepare bound and during() control lane also cover this delay/request.
// Restore uses its epoch attempt budget instead of nesting another retry.
async fn request_audio_key<K, KF>(mut request: K, retry_timeout: bool)
    -> std::result::Result<librespot_core::audio_key::AudioKey, librespot_core::Error>
where
    K: FnMut() -> KF,
    KF: std::future::Future<Output=std::result::Result<librespot_core::audio_key::AudioKey, librespot_core::Error>>,
{
    match request().await {
        Err(error) if retry_timeout && classify_audio_key(&error).cause=="timeout" => {
            audio_key_failure(error);
            tokio::time::sleep(Duration::from_millis(200)).await;
            request().await
        }
        result => result,
    }
}

// Membership is advisory: selection failure or real cancellation drops both
// futures, including when selection completed before the membership request.
pub(crate) async fn select_with_lookup(
    selection:impl std::future::Future<Output=Result<()>>,
    lookup:impl std::future::Future<Output=Option<bool>>,
    cancellation:&mut Cancellation,
)->Result<Option<bool>> {
    tokio::select! {biased;
        _=&mut *cancellation=>Err(Failure::new("resident_playback",1)),
        result=async {
            let (_,saved)=tokio::try_join!(selection,async {Ok::<_,Failure>(lookup.await)})?;
            Ok(saved)
        }=>result,
    }
}

#[derive(Default)]
pub(crate) struct PrepareTiming {
    pub stop_ms:u64, pub scratch_ms:u64, pub metadata_ms:u64, pub stream_ms:u64, pub key_ms:u64,
    pub resolve_ms:u64,
}
fn millis(start:Instant)->u64 {start.elapsed().as_millis().min(u64::MAX as u128)as u64}
pub(super) async fn preflight_resident(
    session: &Session, uri: &str, retry_key_timeout: bool, cancellation: &mut Cancellation,
) -> Result<librespot_playback::player::PreparedAudio> {
    preflight_timed(session,uri,retry_key_timeout,cancellation,&mut PrepareTiming::default()).await
}
pub(crate) async fn preflight_timed(session:&Session,uri:&str,retry_key_timeout:bool,cancellation:&mut Cancellation,
    timing:&mut PrepareTiming) -> Result<librespot_playback::player::PreparedAudio> {
    if !crate::catalog::valid_track(uri) { return Err(Failure::new("metadata", 3)); }
    let scratch_started=Instant::now();
    wait_scratch_idle(librespot_audio::scratch::reserved_bytes, cancellation).await?;
    timing.scratch_ms=millis(scratch_started);
    let measured=Mutex::new(PrepareTiming::default());
    // Includes all metadata/key/exact spool attempts, not a timeout per alternative.
    let spool = Mutex::new(None);
    // The storage, key and stream futures are large. Keep them out of each
    // nested retry / recovery frame on the resident thread's limited stack.
    let attempt = Box::pin(prepare_audio_admitted(uri,
        |id| {let measured=&measured; async move {
            let start=Instant::now();
            let result=AudioItem::get_file(session,id).await;
            measured.lock().unwrap().metadata_ms+=millis(start);
            result
        }},
        |id, file, format| {
            let spool = &spool;
            let measured = &measured;
            async move {
                let rate = (bitrate(format) * 1024 / 8) as usize;
                let (key, opened) = prepare_candidate(
                    async {let start=Instant::now();let result=request_audio_key(||session.audio_key().request(id,file),retry_key_timeout).await;
                        measured.lock().unwrap().key_ms+=millis(start);result},
                    async {
                        let start=Instant::now();
                        let result=librespot_audio::AudioFile::resolve(session,file).await;
                        measured.lock().unwrap().resolve_ms+=millis(start);
                        result
                    },
                    |source| async move {let start=Instant::now();let result=librespot_playback::player::PreparedSpool::open(source,rate).await;
                        measured.lock().unwrap().stream_ms+=millis(start);result},
                ).await?;
                *spool.lock().unwrap() = Some(opened);
                Ok(key)
            }
        }, advisory_admit));
    let prepared = bounded("track_prepare", 30, attempt, cancellation).await?;
    let measured=measured.into_inner().unwrap();
    timing.metadata_ms=measured.metadata_ms;
    timing.resolve_ms=measured.resolve_ms;
    timing.stream_ms+=measured.resolve_ms+measured.stream_ms;
    timing.key_ms=measured.key_ms;
    Ok(librespot_playback::player::PreparedAudio { spool: spool.into_inner().unwrap(), ..prepared })
}

fn scratch_events(path:&Path)->std::io::Result<tokio::io::unix::AsyncFd<std::os::fd::OwnedFd>> {
    use std::os::{fd::{AsRawFd,FromRawFd,OwnedFd},unix::ffi::OsStrExt};
    let path=std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let fd=unsafe{libc::inotify_init1(libc::IN_NONBLOCK|libc::IN_CLOEXEC)};
    if fd<0 {return Err(std::io::Error::last_os_error());}
    let fd=unsafe{OwnedFd::from_raw_fd(fd)};
    if unsafe{libc::inotify_add_watch(fd.as_raw_fd(),path.as_ptr(),libc::IN_CLOSE|libc::IN_ONLYDIR|libc::IN_DONT_FOLLOW)}<0 {
        return Err(std::io::Error::last_os_error());
    }
    tokio::io::unix::AsyncFd::new(fd)
}
async fn wait_scratch_idle(reserved:impl FnMut()->u64,cancellation:&mut Cancellation)->Result<()> {
    wait_scratch_idle_at(crate::service_config::scratch_dir(),reserved,cancellation).await
}
async fn wait_scratch_idle_at(path:&Path,mut reserved:impl FnMut()->u64,cancellation:&mut Cancellation)->Result<()> {
    use std::os::fd::AsRawFd;
    if reserved()==0 {return Ok(());}
    // Register before rechecking the predicate. Closing either handle of an
    // unlinked spool notifies its parent; the last reservation owns a handle too.
    let mut events=scratch_events(path).ok();
    let deadline=tokio::time::Instant::now()+Duration::from_secs(1);
    loop {
        if reserved()==0 {return Ok(());}
        tokio::select! {biased;
            _=&mut *cancellation=>return Err(Failure::new("cancelled",1)),
            _=tokio::time::sleep_until(deadline)=>return Ok(()),
            result=async {
                if let Some(events)=events.as_ref() {
                    let mut ready=events.readable().await?;
                    let mut bytes=[0u8;4096];
                    let n=unsafe{libc::read(events.get_ref().as_raw_fd(),bytes.as_mut_ptr().cast(),bytes.len())};
                    ready.clear_ready();
                    if n==0 {return Err(std::io::ErrorKind::UnexpectedEof.into());}
                    if n<0 && std::io::Error::last_os_error().kind()!=std::io::ErrorKind::WouldBlock {return Err(std::io::Error::last_os_error());}
                    Ok(())
                }else{tokio::time::sleep(Duration::from_millis(75)).await;Ok(())}
            }=>{if result.is_err(){events=None;}},
        }
        // The unchanged one-second grace only delays admission. Its expiry or
        // an unavailable watcher cannot bypass the authoritative exact check.
    }
}

#[cfg(any(test, feature = "qualification"))]
async fn probe_track(
    session: &Session,
    uri: &str,
    state: &Shared,
    cancellation: &mut Cancellation,
    shutdown: bool,
) -> Result<()> {
    let expected = SpotifyUri::from_uri(uri).map_err(|_| Failure::new("metadata", 3))?;
    let item = bounded(
        "metadata",
        10,
        async {
            AudioItem::get_file(session, expected.clone())
                .await
                .map_err(metadata_failure)
        },
        cancellation,
    )
    .await?;
    if item.track_id != expected || item.uri != uri {
        return Err(local_metadata_failure("identity_mismatch", 9));
    }
    if item.availability.is_err() {
        return Err(local_metadata_failure("availability_rejected", 9));
    }
    let file =
        select_file(&item).ok_or_else(|| local_metadata_failure("no_supported_format", 14))?;
    state
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .metadata_accepted = true;
    drop(item);
    let track_id = SpotifyId::try_from(&expected).map_err(|_| Failure::new("metadata", 3))?;
    let mut key = bounded(
        "audio_key",
        10,
        async {
            session
                .audio_key()
                .request(track_id, file)
                .await
                .map_err(audio_key_failure)
        },
        cancellation,
    )
    .await?;
    key.0.zeroize();
    state
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .audio_key_accepted = true;
    let sink_state = state.clone();
    let player = Player::new(
        PlayerConfig {
            bitrate: PREFERRED_BITRATE,
            gapless: false,
            normalisation: false,
            passthrough: false,
            ditherer: None,
            position_update_interval: None,
            ..Default::default()
        },
        session.clone(),
        Box::new(NoOpVolume),
        move || Box::new(CountSink { state: sink_state }),
    ).map_err(|_| Failure::new("resident_playback", 9))?;
    let event_state = state.clone();
    let event_expected = expected.clone();
    player.set_event_callback(Some(Box::new(move |event| {
        observe(event, &event_expected, file, &event_state)
    })));
    player.load(expected, true, 0);
    let result = bounded(
        "playback",
        45,
        async {
            loop {
                let observed = snapshot(state);
                if let Some(kind) = observed.failure {
                    return Err(Failure::new("playback", kind));
                }
                if observed.capped
                    || observed
                        .first_output
                        .is_some_and(|first| first.elapsed() >= Duration::from_secs(8))
                {
                    return if observed.pcm_qualified() {
                        Ok(())
                    } else {
                        Err(Failure::new("playback", 9))
                    };
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        },
        cancellation,
    )
    .await;
    player.stop();
    if shutdown {
        session.shutdown();
    }
    // Player::drop joins native loader threads; supervise it without blocking Tokio cancellation.
    let cleanup = tokio::task::spawn_blocking(move || drop(player));
    tokio::time::timeout(Duration::from_secs(5), cleanup)
        .await
        .map_err(|_| Failure::new("playback_cleanup", 4))?
        .map_err(|_| Failure::new("playback_cleanup", 13))?;
    result?;
    if !snapshot(state).pcm_qualified() {
        return Err(Failure::new("playback", 9));
    }
    Ok(())
}

#[cfg(any(test, feature = "qualification"))]
pub fn fixture_checks() -> Result<u32> {
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<()> {
        if !passed {
            return Err(Failure::new("fixture", 13));
        }
        checks += 1;
        Ok(())
    };
    let fresh = || Arc::new(Mutex::new(State::default()));
    let mut converter = Converter::new(None);
    let state = fresh();
    let mut sink = CountSink {
        state: state.clone(),
    };
    check(
        sink.write(AudioPacket::Samples(vec![0.5, -0.5]), &mut converter)
            .is_err(),
    )?;
    let state = fresh();
    let mut sink = CountSink {
        state: state.clone(),
    };
    check(sink.start().is_ok())?;
    check(
        sink.write(AudioPacket::Samples(vec![0.0, 0.0]), &mut converter)
            .is_ok(),
    )?;
    check(snapshot(&state).pcm_nonzero_samples == 0 && snapshot(&state).pcm_samples == 2)?;
    check(
        sink.write(AudioPacket::Samples(vec![0.5, -0.5]), &mut converter)
            .is_ok(),
    )?;
    check(snapshot(&state).pcm_nonzero_samples == 2 && snapshot(&state).pcm_samples == 4)?;
    for packet in [
        AudioPacket::Raw(vec![1, 2]),
        AudioPacket::Samples(vec![0.0]),
        AudioPacket::Samples(vec![f64::NAN, 0.0]),
        AudioPacket::Samples(vec![f64::INFINITY, 0.0]),
    ] {
        let state = fresh();
        let mut sink = CountSink {
            state: state.clone(),
        };
        sink.start().map_err(|_| Failure::new("fixture", 13))?;
        check(sink.write(packet, &mut converter).is_err() && snapshot(&state).pcm_samples == 0)?;
    }
    let state = fresh();
    let mut sink = CountSink {
        state: state.clone(),
    };
    sink.start().map_err(|_| Failure::new("fixture", 13))?;
    check(
        sink.write(
            AudioPacket::Samples(vec![0.5; MAX_SAMPLES as usize + 6]),
            &mut converter,
        )
        .is_ok(),
    )?;
    check(
        snapshot(&state).pcm_samples == MAX_SAMPLES
            && snapshot(&state).pcm_nonzero_samples == MAX_SAMPLES,
    )?;
    check(
        sink.write(AudioPacket::Samples(vec![0.5, 0.5]), &mut converter)
            .is_err()
            && snapshot(&state).pcm_samples == MAX_SAMPLES,
    )?;
    check(!snapshot(&state).pcm_qualified())?;
    let expected = SpotifyUri::from_uri(TRACK).map_err(|_| Failure::new("fixture", 3))?;
    observe(
        &PlayerEvent::Playing {
            play_request_id: 1,
            track_id: expected.clone(),
            position_ms: 0,
        },
        &expected,
        FileId([0; 20]),
        &state,
    );
    check(snapshot(&state).playing_matched)?;
    observe(
        &PlayerEvent::Unavailable {
            play_request_id: 1,
            track_id: expected,
        },
        &SpotifyUri::from_uri(TRACK).map_err(|_| Failure::new("fixture", 3))?,
        FileId([0; 20]),
        &state,
    );
    check(snapshot(&state).failure.is_some())?;
    let state = fresh();
    let expected = SpotifyUri::from_uri(TRACK).map_err(|_| Failure::new("fixture", 3))?;
    observe(
        &PlayerEvent::Playing {
            play_request_id: 2,
            track_id: SpotifyUri::from_uri("spotify:track:0123456789ABCDEFGHIJKL")
                .map_err(|_| Failure::new("fixture", 3))?,
            position_ms: 0,
        },
        &expected,
        FileId([0; 20]),
        &state,
    );
    check(!snapshot(&state).playing_matched && snapshot(&state).failure == Some(9))?;
    let state = fresh();
    {
        let mut observed = state.lock().unwrap_or_else(|error| error.into_inner());
        observed.pcm_started = true;
        observed.first_output = Some(Instant::now() - Duration::from_secs(9));
    }
    let mut sink = CountSink {
        state: state.clone(),
    };
    check(
        sink.write(AudioPacket::Samples(vec![0.5, 0.5]), &mut converter)
            .is_err()
            && snapshot(&state).pcm_samples == 0,
    )?;
    let file = FileId([0; 20]);
    let item = |track_id: SpotifyUri, uri: &str, selected: FileId| {
        let mut files = AudioFiles::default();
        files.insert(AudioFileFormat::OGG_VORBIS_160, selected);
        Box::new(AudioItem {
            track_id,
            uri: uri.into(),
            files,
            name: String::new(),
            covers: Vec::new(),
            language: Vec::new(),
            duration_ms: 8000,
            is_explicit: false,
            availability: Ok(()),
            alternatives: None,
            unique_fields: UniqueFields::Local {
                artists: None,
                album: None,
                album_artists: None,
                number: None,
                disc_number: None,
                path: std::path::PathBuf::new(),
            },
        })
    };
    let state = fresh();
    observe(
        &PlayerEvent::TrackChanged {
            audio_item: item(expected.clone(), TRACK, file),
        },
        &expected,
        file,
        &state,
    );
    check(snapshot(&state).track_changed_matched && snapshot(&state).failure.is_none())?;
    let different_uri = "spotify:track:4cOdK2wGLETKBW3PvgPWqT";
    let different = SpotifyUri::from_uri(different_uri).map_err(|_| Failure::new("fixture", 3))?;
    let state = fresh();
    observe(
        &PlayerEvent::TrackChanged {
            audio_item: item(different.clone(), different_uri, file),
        },
        &different,
        file,
        &state,
    );
    check(snapshot(&state).track_changed_matched && snapshot(&state).failure.is_none())?;
    let state = fresh();
    observe(
        &PlayerEvent::TrackChanged {
            audio_item: item(different.clone(), TRACK, file),
        },
        &different,
        file,
        &state,
    );
    check(!snapshot(&state).track_changed_matched && snapshot(&state).failure == Some(9))?;
    for invalid in [
        item(
            SpotifyUri::from_uri("spotify:track:0123456789ABCDEFGHIJKL")
                .map_err(|_| Failure::new("fixture", 3))?,
            TRACK,
            file,
        ),
        item(expected.clone(), TRACK, FileId([1; 20])),
        item(
            expected.clone(),
            "spotify:track:0123456789ABCDEFGHIJKL",
            file,
        ),
    ] {
        let state = fresh();
        observe(
            &PlayerEvent::TrackChanged {
                audio_item: invalid,
            },
            &expected,
            file,
            &state,
        );
        check(!snapshot(&state).track_changed_matched && snapshot(&state).failure == Some(9))?;
    }
    let mut proof = State {
        metadata_accepted: true,
        audio_key_accepted: true,
        track_changed_matched: true,
        playing_matched: true,
        pcm_started: true,
        pcm_finite: true,
        pcm_samples: MIN_SAMPLES - 2,
        pcm_nonzero_samples: 1,
        ..Default::default()
    };
    check(!proof.pcm_qualified())?;
    proof.pcm_samples = MIN_SAMPLES;
    check(proof.pcm_qualified())?;
    proof.pcm_nonzero_samples = 0;
    check(!proof.pcm_qualified())?;
    proof.pcm_nonzero_samples = 1;
    proof.pcm_samples = MAX_SAMPLES + 2;
    check(!proof.pcm_qualified())?;
    for (error, cause, kind, status) in [
        (
            librespot_core::Error::unavailable(librespot_metadata::MetadataError::InvalidDuration(
                -999,
            )),
            "invalid_duration",
            14,
            0,
        ),
        (
            librespot_core::Error::unavailable(
                librespot_metadata::MetadataError::ExplicitContentFiltered,
            ),
            "explicit_filtered",
            14,
            0,
        ),
        (
            librespot_core::Error::unavailable(librespot_metadata::MetadataError::Empty),
            "empty_metadata",
            14,
            0,
        ),
        (
            librespot_core::Error::unavailable(librespot_metadata::MetadataError::NonPlayable),
            "nonplayable_metadata",
            14,
            0,
        ),
        (
            librespot_core::http_client::HttpClientError::StatusCode(
                hyper::StatusCode::SERVICE_UNAVAILABLE,
            )
            .into(),
            "http_status",
            14,
            503,
        ),
        (
            librespot_core::http_client::HttpClientError::StatusCode(hyper::StatusCode::FORBIDDEN)
                .into(),
            "http_status",
            7,
            403,
        ),
        (
            librespot_core::Error::unavailable("SYNTHETIC-SECRET-NOT-FOR-OUTPUT"),
            "other_core_error",
            14,
            0,
        ),
    ] {
        let diagnostic = classify_metadata(&error);
        check(
            diagnostic
                == MetadataDiagnostic {
                    cause,
                    kind,
                    http_status: status,
                },
        )?;
        let event = diagnostic_event(diagnostic);
        check(
            event.as_object().is_some_and(|fields| fields.len() == 4)
                && !event
                    .to_string()
                    .contains("SYNTHETIC-SECRET-NOT-FOR-OUTPUT")
                && !event.to_string().contains("-999"),
        )?;
    }
    use librespot_core::audio_key::AudioKeyError;
    for (error, cause, kind, received, code) in [
        (AudioKeyError::Refused(0).into(), "ap_refused", 14, true, 0),
        (AudioKeyError::Refused(2).into(), "ap_refused", 14, true, 2),
        (
            AudioKeyError::Refused(u16::MAX).into(),
            "ap_refused",
            14,
            true,
            u16::MAX,
        ),
        (AudioKeyError::AesKey.into(), "legacy_refused", 14, false, 0),
        (AudioKeyError::Timeout.into(), "timeout", 10, false, 0),
        (AudioKeyError::Channel.into(), "channel", 10, false, 0),
        (
            AudioKeyError::Packet(0xff).into(),
            "unexpected_packet",
            12,
            false,
            0,
        ),
        (
            AudioKeyError::Sequence(u32::MAX).into(),
            "sequence",
            10,
            false,
            0,
        ),
        (
            librespot_core::Error::unavailable("SYNTHETIC-SECRET-NOT-FOR-OUTPUT"),
            "other_core_error",
            14,
            false,
            0,
        ),
    ] {
        let diagnostic = classify_audio_key(&error);
        check(
            diagnostic
                == AudioKeyDiagnostic {
                    cause,
                    kind,
                    refusal_code_received: received,
                    refusal_code: code,
                },
        )?;
        let event = audio_key_diagnostic_event(diagnostic);
        check(
            event.as_object().is_some_and(|fields| fields.len() == 5)
                && !event
                    .to_string()
                    .contains("SYNTHETIC-SECRET-NOT-FOR-OUTPUT")
                && !event.to_string().contains("4294967295")
                && !event.to_string().contains("255"),
        )?;
    }
    Ok(checks)
}

#[cfg(test)]
mod unplayable_tests {
    use super::*;
    use librespot_core::audio_key::{AudioKey,AudioKeyError};
    use librespot_metadata::{artist::ArtistsWithRole,track::Tracks,availability::UnavailabilityReason};
    use std::{cell::RefCell,future::ready};
    fn uri(n:u32)->SpotifyUri {SpotifyUri::from_uri(&format!("spotify:track:{n:022}")).unwrap()}
    fn item(n:u32,files:&[(AudioFileFormat,u8)]) -> AudioItem {
        let track_id=uri(n);
        AudioItem {uri:track_id.to_uri().unwrap(),track_id,
            files:AudioFiles(files.iter().map(|(format,n)|(*format,FileId([*n;20]))).collect()),
            name:"synthetic".into(),covers:vec![],language:vec![],duration_ms:1000,is_explicit:false,
            availability:Ok(()),alternatives:None,
            unique_fields:UniqueFields::Track{artists:ArtistsWithRole(vec![]),album:"synthetic".into(),
                album_artists:vec![],popularity:0,number:1,disc_number:1}}
    }

    #[tokio::test(flavor = "current_thread")]
    async fn strict_player_lends_interleaved_samples_to_sink_after_gain() {
        use librespot_playback::{decoder::{AudioDecoder, SymphoniaDecoder}, mixer::VolumeGetter};
        use std::io::Cursor;
        use tokio::sync::oneshot;

        struct HalfVolume;
        impl VolumeGetter for HalfVolume {
            fn attenuation_factor(&self) -> f64 { 0.5 }
        }

        struct Compare {
            reference: SymphoniaDecoder,
            finished: Option<oneshot::Sender<usize>>,
            packets: usize,
        }
        impl Sink for Compare {
            fn write(&mut self, packet: AudioPacket, _: &mut Converter) -> SinkResult<()> {
                assert!(matches!(packet, AudioPacket::Borrowed(_)));
                let data = packet.samples().unwrap();
                assert!(!data.is_empty());
                // The player skips zero-length overlap packets.
                loop {
                    let (_, expected) = self.reference.next_packet().unwrap().unwrap();
                    let original = expected.samples().unwrap();
                    if original.is_empty() { continue; }
                    assert_eq!(data.len(), original.len());
                    assert!(data.iter().zip(original).all(|(&out, &input)| out == input * 0.5));
                    break;
                }
                self.packets += 1;
                Ok(())
            }

            fn finish(&mut self) -> SinkResult<()> {
                assert!(self.reference.next_packet().unwrap().is_none());
                self.finished.take().unwrap().send(self.packets).unwrap();
                Ok(())
            }
        }

        let (tx, rx) = oneshot::channel();
        let bytes = include_bytes!("../fixtures/highpacket.ogg");
        let session = Session::new(Default::default(), None);
        let player = Player::new(
            PlayerConfig { normalisation: false, ditherer: None, ..Default::default() },
            session.clone(),
            Box::new(HalfVolume),
            move || {
                let mut reference = SymphoniaDecoder::new_strict(Cursor::new(bytes.to_vec())).unwrap();
                reference.bind_play_request(1, 0).unwrap();
                Box::new(Compare { reference, finished: Some(tx), packets: 0 })
            },
        ).unwrap();
        let track = item(1, &[(AudioFileFormat::OGG_VORBIS_160, 1)]);
        tokio::time::timeout(Duration::from_secs(8), async {
            player.fixture_strict_ogg(track, bytes.to_vec(), bytes.len() as u64).await.unwrap().unwrap();
            assert_eq!(rx.await.unwrap(), 130);
        }).await.unwrap();
        drop(player);
        session.shutdown();
    }

    #[tokio::test(start_paused=true)]
    async fn select_key_timeout_retries_once_and_stays_cancellable() {
        for (retry, failures, expected_calls, success) in [(true,1,2,true),(true,2,2,false),(false,1,1,false)] {
            let mut calls=0;
            let result=request_audio_key(|| {
                calls+=1;
                ready(if calls<=failures {Err(AudioKeyError::Timeout.into())}else{Ok(AudioKey([7;16]))})
            },retry).await;
            assert_eq!(calls,expected_calls);assert_eq!(result.is_ok(),success);
        }
        for error in [AudioKeyError::Channel,AudioKeyError::Refused(2),AudioKeyError::Sequence(3)] {
            let mut error=Some(error);let mut calls=0;
            let result=request_audio_key(|| {calls+=1;ready(Err(error.take().expect("must not retry").into()))},true).await;
            assert!(result.is_err());assert_eq!(calls,1);
        }
        let mut calls=0;
        let mut cancel:Cancellation=Box::pin(async {tokio::time::sleep(Duration::from_millis(100)).await;Ok(())});
        let result=bounded("track_prepare",30,async {
            request_audio_key(|| {calls+=1;ready(Err(AudioKeyError::Timeout.into()))},true).await.map_err(audio_key_failure)
        },&mut cancel).await;
        assert_eq!(result.err().unwrap().kind,1);assert_eq!(calls,1);
    }
    #[tokio::test]
    async fn restore_preflight_emits_safe_key_failure_diagnostics() {
        if std::env::var_os("DISC_KEY_DIAGNOSTIC_TEST_CHILD").is_none() {
            let result=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","playback::unplayable_tests::restore_preflight_emits_safe_key_failure_diagnostics","--nocapture"])
                .env("DISC_KEY_DIAGNOSTIC_TEST_CHILD","1").output().unwrap();
            assert!(result.status.success());
            let output=String::from_utf8(result.stdout).unwrap();
            for cause in ["timeout","channel","other_core_error"] {
                assert!(output.lines().filter_map(|line|serde_json::from_str::<serde_json::Value>(line).ok())
                    .any(|event|event["event"]=="qualification_audio_key_diagnostic"&&event["cause"]==cause&&event["kind"]==10));
            }
            assert!(!output.contains("SYNTHETIC-SECRET-NOT-FOR-OUTPUT"));return;
        }
        let a=item(1,&[(AudioFileFormat::OGG_VORBIS_160,1)]);
        for error in [AudioKeyError::Timeout.into(),AudioKeyError::Channel.into(),
            librespot_core::Error::aborted("SYNTHETIC-SECRET-NOT-FOR-OUTPUT")] {
            let mut error=Some(error);
            // Restore calls this shared resolver without an internal key retry.
            let result=prepare_audio_admitted(&a.uri,|_|ready(Ok(a.clone())),
                |_,_,_|ready(Err(CandidateError::Key(error.take().unwrap()))),|_,_|Ok(())).await;
            let error=result.err().unwrap();assert_eq!(error.phase,"audio_key");assert_eq!(error.kind,10);
        }
    }
    #[test]
    fn qualification_matches_the_frozen_player_but_live_candidates_are_ogg_only() {
        use AudioFileFormat::*;
        assert_eq!(PREFERRED_BITRATE, Bitrate::Bitrate320);
        let files = [(OGG_VORBIS_320, 1), (MP3_320, 2), (MP3_256, 3),
            (OGG_VORBIS_160, 4), (MP3_160, 5), (OGG_VORBIS_96, 6), (MP3_96, 7)];
        for (i, (_, id)) in files.iter().enumerate() {
            assert_eq!(select_file(&item(1, &files[i..])), Some(FileId([*id; 20])));
        }
        assert_eq!(ogg_files(&item(1, &files)), vec![(OGG_VORBIS_320, FileId([1; 20])),
            (OGG_VORBIS_160, FileId([4; 20])), (OGG_VORBIS_96, FileId([6; 20]))]);
    }

    #[tokio::test]
    async fn prefer_high_quality_and_bind_only_the_exact_admitted_source() {
        use AudioFileFormat::{OGG_VORBIS_320 as High, OGG_VORBIS_160 as Normal, OGG_VORBIS_96 as Low};
        let source = item(1, &[(Normal, 2), (Low, 3), (High, 1)]);
        assert_eq!(select_file(&source), Some(FileId([1;20])));
        for (accepted, format) in [(1, High), (2, Normal), (3, Low)] {
            let requests = RefCell::new(Vec::new());
            let prepared = prepare_audio(&source.uri, |_| ready(Ok(source.clone())), |_, file| {
                requests.borrow_mut().push(file);
                ready(if file == FileId([accepted;20]) { Ok(AudioKey([7;16])) }
                      else { Err(AudioKeyError::Refused(1).into()) })
            }).await.ok().unwrap();
            assert_eq!(*requests.borrow(), (1..=accepted).map(|id| FileId([id;20])).collect::<Vec<_>>());
            assert_eq!(prepared.format, format);
            assert_eq!(prepared.file, FileId([accepted;20]));
            assert_eq!(prepared.item.files.len(), 1);
            assert_eq!(select_file(&prepared.item), Some(prepared.file));
        }
    }

    #[tokio::test]
    async fn scratch_refusal_never_becomes_track_unavailable_and_checks_are_lazy() {
        let a=item(1,&[(AudioFileFormat::OGG_VORBIS_160,1),(AudioFileFormat::OGG_VORBIS_96,2),
            (AudioFileFormat::OGG_VORBIS_320,3)]);
        let checks=RefCell::new(vec![]);
        let keys=RefCell::new(vec![]);
        let result=prepare_audio_admitted(&a.uri,|_|ready(Ok(a.clone())),
            |_,file,_| {keys.borrow_mut().push(file);ready(Ok(AudioKey([7;16])))},
            |_,format| {checks.borrow_mut().push(format);Err(std::io::Error::from_raw_os_error(libc::ENOMEM))}).await;
        assert_eq!(result.err().unwrap().phase,"scratch_memory");assert!(keys.borrow().is_empty());
        assert_eq!(*checks.borrow(),OGG_FORMATS);
        checks.borrow_mut().clear();
        let result=prepare_audio_admitted(&a.uri,|_|ready(Ok(a.clone())),
            |_,file,_| {keys.borrow_mut().push(file);ready(Ok(AudioKey([7;16])))},
            |_,format| {checks.borrow_mut().push(format);
                if format==AudioFileFormat::OGG_VORBIS_320 {Err(std::io::Error::from_raw_os_error(libc::ENOMEM))}else{Ok(())}}).await.ok().unwrap();
        assert_eq!(result.format,AudioFileFormat::OGG_VORBIS_160);
        assert_eq!(*checks.borrow(),[AudioFileFormat::OGG_VORBIS_320,AudioFileFormat::OGG_VORBIS_160]);
        assert_eq!(*keys.borrow(),vec![FileId([1;20])]);
    }
    #[tokio::test]
    async fn exact_creation_refusal_falls_back_before_binding_file() {
        for errno in [libc::ENOMEM,libc::ENOSPC,libc::EFBIG] {
            let a=item(1,&[(AudioFileFormat::OGG_VORBIS_160,1),(AudioFileFormat::OGG_VORBIS_96,2)]);
            let calls=RefCell::new(vec![]);
            let p=prepare_audio_admitted(&a.uri,|_|ready(Ok(a.clone())),|_,file,_| {
                calls.borrow_mut().push(file);
                ready(if file==FileId([1;20]) {Err(CandidateError::File(std::io::Error::from_raw_os_error(errno).into()))}else{Ok(AudioKey([7;16]))})
            },|_,_|Ok(())).await.ok().unwrap();
            assert_eq!(*calls.borrow(),vec![FileId([1;20]),FileId([2;20])]);
            assert_eq!(p.format,AudioFileFormat::OGG_VORBIS_96);assert_eq!(select_file(&p.item),Some(p.file));
            let result=prepare_audio_admitted(&a.uri,|_|ready(Ok(a.clone())),
                |_,_,_|ready(Err(CandidateError::File(std::io::Error::from_raw_os_error(errno).into()))),|_,_|Ok(())).await;
            assert_eq!(result.err().unwrap().phase,"scratch_memory");
        }
    }
    async fn must_not_open(_: ()) -> std::result::Result<(),librespot_core::Error> {
        panic!("stream opened before the key and location were both accepted")
    }

    #[tokio::test(start_paused=true)]
    async fn refusal_cancels_the_pending_location_and_takes_precedence_over_an_error() {
        use std::cell::Cell;
        let resolving=Cell::new(false);
        let (tx, rx)=tokio::sync::oneshot::channel::<()>();
        let result=prepare_candidate(
            async {tokio::task::yield_now().await; Err(AudioKeyError::Refused(1).into())},
            async {
                resolving.set(true);
                tokio::time::timeout(Duration::from_secs(1),rx).await.unwrap().unwrap();
                Ok(())
            },
            must_not_open,
        ).await;
        assert!(resolving.get() && tx.is_closed());
        assert!(matches!(result,Err(CandidateError::Key(_))));
        let result=prepare_candidate(
            async {tokio::task::yield_now().await; Err(AudioKeyError::Refused(1).into())},
            ready(Err(librespot_core::Error::unavailable("location"))),
            must_not_open,
        ).await;
        assert!(matches!(result,Err(CandidateError::Key(_))));
        let result=prepare_candidate(
            ready(Ok(AudioKey([7;16]))),
            ready(Err(librespot_core::Error::unavailable("location"))),
            must_not_open,
        ).await;
        assert!(matches!(result,Err(CandidateError::File(_))));
    }
    #[tokio::test(start_paused=true)]
    async fn cancelled_after_authorization_drops_pending_location_without_opening() {
        let (tx,rx)=tokio::sync::oneshot::channel::<()>();
        let candidate=prepare_candidate(
            ready(Ok(AudioKey([7;16]))),
            async {rx.await.unwrap(); Ok(())},
            must_not_open,
        );
        let mut cancel:Cancellation=Box::pin(async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            Ok(())
        });
        let result: Result<()> = bounded("track_prepare",30,async {
            let _=candidate.await;
            panic!("pending location completed before cancellation")
        },&mut cancel).await;
        assert_eq!(result.err().unwrap().kind,1);
        assert!(tx.is_closed());
    }
    #[tokio::test(start_paused=true)]
    async fn overlap_location_and_key_but_open_only_after_both() {
        use tokio::time::{sleep,Instant};
        let start=Instant::now();
        let result=prepare_candidate(
            async {sleep(Duration::from_millis(160)).await; Ok(AudioKey([7;16]))},
            async {sleep(Duration::from_millis(110)).await; Ok(42)},
            |location| async move {assert_eq!(location,42); Ok(start.elapsed())},
        ).await;
        let (_,elapsed)=result.ok().unwrap();
        assert_eq!(elapsed,Duration::from_millis(160));
    }
    #[tokio::test]
    async fn refused_key_does_not_reserve_spool_before_bitrate_fallback() {
        use std::cell::Cell;
        let mut a=item(1,&[(AudioFileFormat::OGG_VORBIS_160,1),(AudioFileFormat::OGG_VORBIS_96,2)]);
        a.duration_ms=12*60*1000;
        let reserved=Cell::new(0u64);
        let opened=RefCell::new(vec![]);
        let result=prepare_audio_admitted(&a.uri,|_|ready(Ok(a.clone())),|_,file,format| {
            let reserved=&reserved;let opened=&opened;
            async move {
                let (key,())=prepare_candidate(
                    ready(if file==FileId([1;20]) {Err(AudioKeyError::Refused(2).into())} else {Ok(AudioKey([7;16]))}),
                    ready(Ok(file)),
                    |file| { opened.borrow_mut().push(file);
                        // Models a fetch writer retaining its reservation until cancellation is polled.
                        reserved.set(estimated_spool_bytes(12*60*1000,bitrate(format)));
                        ready(Ok(())) },
                ).await?;
                Ok(key)
            }
        },|_,_|if reserved.get()==0 {Ok(())}else{Err(std::io::Error::from_raw_os_error(libc::ENOMEM))}).await;
        assert!(result.is_ok(),"refused key must not block the lower-bitrate candidate");
        assert_eq!(result.ok().unwrap().format,AudioFileFormat::OGG_VORBIS_96);
        assert_eq!(*opened.borrow(),vec![FileId([2;20])]);
    }
    #[tokio::test]
    async fn key_errors_and_cancellation_never_start_spool() {
        use std::cell::Cell;
        for error in [AudioKeyError::Timeout,AudioKeyError::Channel,AudioKeyError::Sequence(3)] {
            let opened=Cell::new(false);
            let result=prepare_candidate(ready(Err(error.into())),ready(Ok(())),
                |()|{opened.set(true);ready(Ok(()))}).await;
            assert!(matches!(result,Err(CandidateError::Key(_))));
            assert!(!opened.get());
        }
        let opened=Cell::new(false);
        let candidate=prepare_candidate(
            std::future::pending::<std::result::Result<AudioKey,librespot_core::Error>>(),ready(Ok(())),
            |()|{opened.set(true);ready(Ok(()))});
        tokio::pin!(candidate);
        tokio::select! {biased;
            _=&mut candidate=>panic!("pending key unexpectedly completed"),
            _=ready(())=>{},
        }
        assert!(!opened.get());
    }
    #[tokio::test]
    async fn spool_failures_keep_file_origin_and_do_not_try_another_asset() {
        let a=item(1,&[(AudioFileFormat::OGG_VORBIS_160,1),(AudioFileFormat::OGG_VORBIS_96,2)]);
        let calls=RefCell::new(vec![]);
        let result=prepare_audio_admitted(&a.uri,|_|ready(Ok(a.clone())),|_,file,_|{
            calls.borrow_mut().push(file);
            async {
                prepare_candidate(ready(Ok(AudioKey([7;16]))),ready(Ok(())),
                    |()|ready(Err::<(),_>(librespot_core::Error::aborted("SYNTHETIC-SECRET-NOT-FOR-OUTPUT"))))
                    .await.map(|(key,())|key)
            }
        },|_,_|Ok(())).await;
        let error=result.err().unwrap();
        assert_eq!(error.phase,"audio_file");assert_eq!(error.kind,10);
        assert_eq!(*calls.borrow(),vec![FileId([1;20])]);
    }
    #[tokio::test]
    async fn unknown_duration_uses_exact_admission_only() {
        for duration in [0,86_400_001,u32::MAX] {
            let mut a=item(1,&[(AudioFileFormat::OGG_VORBIS_160,1)]);a.duration_ms=duration;
            let p=prepare_audio_admitted(&a.uri,|_|ready(Ok(a.clone())),|_,_,_|ready(Ok(AudioKey([7;16]))),
                |_,_|panic!("unknown duration must not use advisory admission")).await.ok().unwrap();
            assert_eq!(p.item.duration_ms,duration);
        }
    }
    #[tokio::test]
    async fn scratch_drain_waits_for_release_is_bounded_and_cancellable() {
        use std::cell::Cell;
        let directory=std::env::temp_dir().join(format!("disc-scratch-notify-{}",std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let path=directory.join("unlinked");std::fs::write(&path,b"synthetic").unwrap();
        let held=std::fs::File::open(&path).unwrap();std::fs::remove_file(path).unwrap();
        let reserved=Cell::new(1);
        let release=async {tokio::time::sleep(Duration::from_millis(30)).await;reserved.set(0);drop(held);};
        let mut cancel:Cancellation=Box::pin(std::future::pending());
        let start=Instant::now();
        let (_,result)=tokio::join!(release,wait_scratch_idle_at(&directory,||reserved.get(),&mut cancel));
        result.ok().unwrap();assert!(start.elapsed()<Duration::from_millis(500));
        let start=Instant::now();let mut calls=0;
        wait_scratch_idle_at(&directory,||{calls+=1;1},&mut cancel).await.ok().unwrap();
        assert_eq!(calls,2);assert!(start.elapsed()<Duration::from_millis(1500));
        let mut cancel:Cancellation=Box::pin(ready(Ok(())));
        assert_eq!(wait_scratch_idle_at(&directory,||1,&mut cancel).await.err().unwrap().kind,1);
        std::fs::remove_dir(directory).unwrap();
    }
    #[tokio::test]
    async fn scratch_without_watcher_polls_release_and_cancellation() {
        use std::cell::Cell;
        let missing=std::env::temp_dir().join(format!("disc-missing-scratch-{}",std::process::id()));
        assert!(!missing.exists());
        let reserved=Cell::new(1);
        let release=async {tokio::time::sleep(Duration::from_millis(20)).await;reserved.set(0);};
        let mut cancel:Cancellation=Box::pin(std::future::pending());
        let start=Instant::now();
        let (_,result)=tokio::join!(release,wait_scratch_idle_at(&missing,||reserved.get(),&mut cancel));
        result.ok().unwrap();assert!(start.elapsed()<Duration::from_millis(400));
        let mut cancel:Cancellation=Box::pin(ready(Ok(())));
        assert_eq!(wait_scratch_idle_at(&missing,||1,&mut cancel).await.err().unwrap().kind,1);
    }
    #[test]
    fn twenty_minute_track_uses_96_with_measured_ram_budget() {
        let mut source = item(1, &[(AudioFileFormat::OGG_VORBIS_160, 1),
            (AudioFileFormat::OGG_VORBIS_96, 2), (AudioFileFormat::OGG_VORBIS_320, 3)]);
        source.duration_ms = 20 * 60 * 1000;
        let available = 42_000_000_u64;
        let reserve = librespot_audio::scratch::RAM_LIMITS.min_available_bytes;
        let files: Vec<_> = ogg_files(&source).into_iter().filter(|(format,_)|
            advisory_bytes(source.duration_ms,*format).is_none_or(|bytes|bytes <= available-reserve)).collect();
        assert_eq!(files, vec![(AudioFileFormat::OGG_VORBIS_96, FileId([2; 20]))]);
        assert_eq!(estimated_spool_bytes(source.duration_ms, 96), 15_840_000);
    }
    #[tokio::test]
    async fn refused_bitrate_falls_back_and_pins_exact_original_identity() {
        let original=item(1,&[(AudioFileFormat::OGG_VORBIS_160,1),(AudioFileFormat::OGG_VORBIS_96,2),
            (AudioFileFormat::AAC_160,3)]);
        let keys=RefCell::new(vec![]);
        let p=prepare_audio(&original.uri,|_|ready(Ok(original.clone())),|track,file| {
            assert_eq!(track,SpotifyId::try_from(&uri(1)).unwrap());keys.borrow_mut().push(file);
            ready(if file==FileId([1;20]){Err(AudioKeyError::Refused(1).into())}else{Ok(AudioKey([7;16]))})
        }).await.ok().unwrap();
        assert_eq!(*keys.borrow(),vec![FileId([1;20]),FileId([2;20])]);
        assert_eq!(p.item.track_id,uri(1));assert_eq!(p.item.uri,original.uri);
        assert_eq!(p.format,AudioFileFormat::OGG_VORBIS_96);assert_eq!(p.file,FileId([2;20]));
        assert_eq!(p.item.files.len(),1);assert_eq!(select_file(&p.item),Some(p.file));
    }
    #[tokio::test]
    async fn relinks_bind_actual_source_identity_and_keep_requested_identity_separate() {
        for restricted in [false,true] {
            let mut original=item(1,&[(AudioFileFormat::OGG_VORBIS_160,1)]);
            if restricted {original.availability=Err(UnavailabilityReason::Blacklisted);}
            original.alternatives=Some(Tracks(vec![uri(1),uri(2),uri(2),uri(3)]));
            let mut alternative=item(2,&[(AudioFileFormat::OGG_VORBIS_320,2)]);
            alternative.alternatives=Some(Tracks(vec![uri(9)])); // no recursive relinks
            let seen=RefCell::new(vec![]);
            let p=prepare_audio(&original.uri,|id| {seen.borrow_mut().push(id.clone());ready(Ok(if id==uri(1){original.clone()}else{alternative.clone()}))},
                |track,file|ready(if track==SpotifyId::try_from(&uri(2)).unwrap()&&file==FileId([2;20]){Ok(AudioKey([7;16]))}else{Err(AudioKeyError::Refused(1).into())})).await.ok().unwrap();
            assert_eq!(*seen.borrow(),vec![uri(1),uri(2)]);assert_eq!(p.requested,uri(1));assert_eq!(p.item.track_id,uri(2));
            assert_eq!(p.file,FileId([2;20]));assert!(p.item.availability.is_ok());
        }
    }
    #[tokio::test]
    async fn all_assets_refused_is_bounded_and_unsupported_formats_are_never_requested() {
        let mut original=item(1,&[]);original.alternatives=Some(Tracks((2..20).map(uri).collect()));
        let seen=RefCell::new(vec![]);let keys=RefCell::new(vec![]);
        let result=prepare_audio(&original.uri,|id| {seen.borrow_mut().push(id.clone());
            let mut a=original.clone();a.uri=id.to_uri().unwrap();a.track_id=id;
            a.files=AudioFiles(OGG_FORMATS.into_iter().enumerate().map(|(i,f)|(f,FileId([i as u8;20]))).collect());
            a.files.insert(AudioFileFormat::AAC_160,FileId([8;20]));ready(Ok(a))},
            |_,file| {keys.borrow_mut().push(file);ready(Err(AudioKeyError::Refused(1).into()))}).await;
        assert_eq!(result.err().unwrap().phase,"track_unavailable");
        assert_eq!(*seen.borrow(),vec![uri(1),uri(2),uri(3),uri(4)]);assert_eq!(keys.borrow().len(),12);
        assert!(!keys.borrow().contains(&FileId([8;20])));
    }
    #[tokio::test]
    async fn restrictions_empty_files_and_bad_identities_do_not_become_playback_evidence() {
        for mut a in [item(1,&[]),item(1,&[(AudioFileFormat::AAC_160,1)]),item(1,&[(AudioFileFormat::OGG_VORBIS_160,1)])] {
            if !a.files.is_empty()&&a.files.contains_key(&AudioFileFormat::OGG_VORBIS_160){a.availability=Err(UnavailabilityReason::Embargo);}
            let result=prepare_audio(&a.uri,|_|ready(Ok(a.clone())),|_,_|{panic!("no key request expected");#[allow(unreachable_code)] ready(Ok(AudioKey([0;16])))}).await;
            assert_eq!(result.err().unwrap().phase,"track_unavailable");
        }
        let mut a=item(1,&[]);a.alternatives=Some(Tracks(vec![uri(2)]));
        let result=prepare_audio(&a.uri,|_|ready(Ok(a.clone())),|_,_|ready(Ok(AudioKey([0;16])))).await;
        assert_eq!(result.err().unwrap().phase,"metadata");
        let wrong=item(2,&[]);
        let result=prepare_audio(&a.uri,|_|ready(Ok(wrong.clone())),|_,_|ready(Ok(AudioKey([0;16])))).await;
        assert_eq!(result.err().unwrap().phase,"metadata");
    }
    #[tokio::test]
    async fn transport_and_protocol_errors_never_trigger_substitution_or_track_skip() {
        for error in [AudioKeyError::Timeout,AudioKeyError::Channel,AudioKeyError::Packet(14)] {
            let a=item(1,&[(AudioFileFormat::OGG_VORBIS_160,1),(AudioFileFormat::OGG_VORBIS_96,2)]);
            let mut error=Some(error);let calls=RefCell::new(0);
            let result=prepare_audio(&a.uri,|_|ready(Ok(a.clone())),|_,_| { *calls.borrow_mut()+=1;ready(Err(error.take().unwrap().into())) }).await;
            assert_eq!(result.err().unwrap().phase,"audio_key");assert_eq!(*calls.borrow(),1);
        }
    }
    #[test]
    fn normal_end_log_and_real_failure_log_stay_distinct() {
        assert!(librespot_playback::player::audio_key_fixture_checks().is_ok());
    }
    #[test]
    fn same_file_id_is_not_retried_as_another_bitrate() {
        let a=item(1,&[(AudioFileFormat::OGG_VORBIS_160,1),(AudioFileFormat::OGG_VORBIS_96,1),(AudioFileFormat::OGG_VORBIS_320,2)]);
        assert_eq!(ogg_files(&a),vec![(AudioFileFormat::OGG_VORBIS_320,FileId([2;20])),(AudioFileFormat::OGG_VORBIS_160,FileId([1;20]))]);
    }
}

#[cfg(test)]
mod selection_lookup_tests {
    use super::*;
    #[tokio::test]
    async fn failed_or_cancelled_select_drops_pending_membership() {
        for phase in ["cancelled","track_unavailable"] {
            let dropped=std::cell::Cell::new(false);
            struct Guard<'a>(&'a std::cell::Cell<bool>);
            impl Drop for Guard<'_> {fn drop(&mut self){self.0.set(true);}}
            let guard=Guard(&dropped);
            let lookup=async move {let _guard=guard;std::future::pending::<Option<bool>>().await};
            let mut cancel:Cancellation=Box::pin(std::future::pending());
            let result=tokio::time::timeout(Duration::from_millis(100),select_with_lookup(
                async {Err(Failure::new(phase,1))},lookup,&mut cancel)).await.unwrap();
            assert_eq!(result.err().unwrap().phase,phase);assert!(dropped.get());
        }
        let mut cancel:Cancellation=Box::pin(std::future::pending());
        assert_eq!(select_with_lookup(async {Ok(())},async {Some(true)},&mut cancel).await.ok(),Some(Some(true)));
        // Cancellation must still win after successful first PCM while lookup waits.
        for select_done in [false,true] {
            let mut cancel:Cancellation=Box::pin(async {tokio::time::sleep(Duration::from_millis(5)).await;Ok(())});
            let result=tokio::time::timeout(Duration::from_millis(100),select_with_lookup(
                async {if !select_done {std::future::pending::<()>().await;}Ok(())},
                std::future::pending(),&mut cancel)).await.unwrap();
            let error=result.err().unwrap();assert_eq!((error.phase,error.kind),("resident_playback",1));
        }
    }
}
