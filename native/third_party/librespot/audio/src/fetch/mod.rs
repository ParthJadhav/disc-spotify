mod receive;

use std::{
    cmp::min,
    fs,
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
    sync::{Condvar, Mutex},
    time::Duration,
};

use futures_util::{StreamExt, TryFutureExt};
use hyper::{Response, StatusCode, body::Incoming, header::CONTENT_RANGE};

use thiserror::Error;
use tokio::sync::{Notify, Semaphore, mpsc, oneshot};

use librespot_core::{Error, FileId, Session, cdn_url::CdnUrl};

use self::receive::audio_file_fetch;

use crate::body::AudioBodyReader;
use crate::range_set::{Range, RangeSet};
use crate::scratch::{ScratchFile, create_audio_spool};

pub type AudioFileResult = Result<(), librespot_core::Error>;

const DOWNLOAD_STATUS_POISON_MSG: &str = "audio download status mutex should not be poisoned";

/// Cooperative cancellation for a single load and its streaming I/O.
/// Does not interrupt decoder CPU work or an in-progress filesystem syscall.
#[derive(Clone)]
pub struct LoadCancellation(Arc<LoadCancellationInner>);
#[derive(Clone)]
pub struct WeakLoadCancellation(Weak<LoadCancellationInner>);
impl WeakLoadCancellation {
    pub fn upgrade(&self) -> Option<LoadCancellation> {
        self.0.upgrade().map(LoadCancellation)
    }
}
struct LoadCancellationInner {
    cancelled: AtomicBool,
    read_progress: AtomicU32,
    changed: Notify,
    streams: Mutex<Vec<Weak<AudioFileShared>>>,
}
impl Default for LoadCancellation {
    fn default() -> Self {
        Self::new()
    }
}
impl std::fmt::Debug for LoadCancellation {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("LoadCancellation")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}
impl LoadCancellation {
    pub fn new() -> Self {
        Self(Arc::new(LoadCancellationInner {
            cancelled: AtomicBool::new(false),
            read_progress: AtomicU32::new(0),
            changed: Notify::new(),
            streams: Mutex::new(Vec::new()),
        }))
    }
    pub fn downgrade(&self) -> WeakLoadCancellation {
        WeakLoadCancellation(Arc::downgrade(&self.0))
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }
    /// Wrapping byte counter, sampled only for change, never a completion witness.
    /// Counts consumed source bytes, not unrelated background download activity.
    pub fn read_progress(&self) -> u32 {
        self.0.read_progress.load(Ordering::Relaxed)
    }
    pub fn record_read(&self, bytes: usize) {
        self.0.read_progress.fetch_add(bytes as u32, Ordering::Relaxed);
    }
    pub fn cancel(&self) {
        if self.0.cancelled.swap(true, Ordering::AcqRel) {
            return;
        }
        self.0.changed.notify_waiters();
        let mut streams = self
            .0
            .streams
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        streams.retain(|stream| {
            if let Some(shared) = stream.upgrade() {
                // Readers test the atomic predicate while holding this same mutex.
                // Acquire it before notifying: a reader cannot miss cancellation
                // between checking its predicate and entering Condvar::wait.
                let _status = shared
                    .download_status
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                shared.cond.notify_all();
                true
            } else {
                false
            }
        });
    }
    pub async fn cancelled(&self) {
        loop {
            let notified = self.0.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
    fn register(&self, shared: &Arc<AudioFileShared>) {
        let mut streams = self
            .0
            .streams
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        streams.retain(|stream| stream.strong_count() > 0);
        streams.push(Arc::downgrade(shared));
        // Registration can race cancellation, including registration after it.
        if self.is_cancelled() {
            let _status = shared
                .download_status
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            shared.cond.notify_all();
        }
    }
    fn check(&self) -> Result<(), Error> {
        if self.is_cancelled() {
            Err(AudioFileError::Cancelled.into())
        } else {
            Ok(())
        }
    }
    fn check_io(&self) -> io::Result<()> {
        if self.is_cancelled() {
            Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                AudioFileError::Cancelled,
            ))
        } else {
            Ok(())
        }
    }
}

#[derive(Error, Debug)]
pub enum AudioFileError {
    #[error("audio load cancelled")]
    Cancelled,
    #[error("other end of channel disconnected")]
    Channel,
    #[error("required header not found")]
    Header,
    #[error("streamer received no data")]
    NoData,
    #[error("no output available")]
    Output,
    #[error("invalid status code {0}")]
    StatusCode(StatusCode),
    #[error("wait timeout exceeded")]
    WaitTimeout,
}

impl From<AudioFileError> for Error {
    fn from(err: AudioFileError) -> Self {
        match err {
            AudioFileError::Cancelled => Error::aborted(err),
            AudioFileError::Channel => Error::aborted(err),
            AudioFileError::Header => Error::unavailable(err),
            AudioFileError::NoData => Error::unavailable(err),
            AudioFileError::Output => Error::aborted(err),
            AudioFileError::StatusCode(_) => Error::failed_precondition(err),
            AudioFileError::WaitTimeout => Error::deadline_exceeded(err),
        }
    }
}

#[derive(Clone)]
pub struct AudioFetchParams {
    /// The minimum size of a block that is requested from the Spotify servers in one request.
    /// This is the block size that is typically requested while doing a `seek()` on a file.
    /// The Symphonia decoder requires this to be a power of 2 and > 32 kB.
    /// Note: smaller requests can happen if part of the block is downloaded already.
    pub minimum_download_size: usize,

    /// The minimum network throughput that we expect. Together with the minimum download size,
    /// this will determine the time we will wait for a response.
    pub minimum_throughput: usize,

    /// The ping time that is used for calculations before a ping time was actually measured.
    pub initial_ping_time_estimate: Duration,

    /// If the measured ping time to the Spotify server is larger than this value, it is capped
    /// to avoid run-away block sizes and pre-fetching.
    pub maximum_assumed_ping_time: Duration,

    /// Extra nominal coverage in the first request for headers and decoder startup.
    /// Bytes are published as they arrive. Playback need not wait for this whole window.
    pub read_ahead_before_playback: Duration,

    /// While playing back, this many seconds of data ahead of the current read position are
    /// requested.
    /// Note: the calculations are done using the nominal bitrate of the file. The actual amount
    /// of audio data may be larger or smaller.
    pub read_ahead_during_playback: Duration,

    /// If the amount of data that is pending (requested but not received) is less than a certain amount,
    /// data is pre-fetched in addition to the read ahead settings above. The threshold for requesting more
    /// data is calculated as `<pending bytes> < PREFETCH_THRESHOLD_FACTOR * <ping time> * <nominal data rate>`
    pub prefetch_threshold_factor: f32,

    /// The time we will wait to obtain status updates on downloading.
    pub download_timeout: Duration,
}

impl Default for AudioFetchParams {
    fn default() -> Self {
        let minimum_download_size = 64 * 1024;
        let minimum_throughput = 8 * 1024;
        Self {
            minimum_download_size,
            minimum_throughput,
            initial_ping_time_estimate: Duration::from_millis(500),
            maximum_assumed_ping_time: Duration::from_millis(1500),
            read_ahead_before_playback: Duration::from_secs(1),
            read_ahead_during_playback: Duration::from_secs(5),
            prefetch_threshold_factor: 4.0,
            download_timeout: Duration::from_secs(
                (minimum_download_size / minimum_throughput) as u64,
            ),
        }
    }
}

static AUDIO_FETCH_PARAMS: OnceLock<AudioFetchParams> = OnceLock::new();

impl AudioFetchParams {
    fn initial_size(&self, bytes_per_second: usize) -> usize {
        // The first 64 KiB used to force a second network round trip after
        // about 1.4 seconds of 320 kbps playback. Request the normal streaming
        // window up front, bounded even for a bad rate or a cancelled load.
        let window = self.read_ahead_before_playback.saturating_add(self.read_ahead_during_playback);
        let bytes = (window.as_secs_f32() * bytes_per_second as f32) as usize;
        bytes.max(self.minimum_download_size).min(256 * 1024)
    }

    pub fn set(params: AudioFetchParams) -> Result<(), AudioFetchParams> {
        AUDIO_FETCH_PARAMS.set(params)
    }

    pub fn get() -> &'static AudioFetchParams {
        AUDIO_FETCH_PARAMS.get_or_init(AudioFetchParams::default)
    }
}

pub enum AudioFile {
    Cached(fs::File),
    CachedCancellable(fs::File, LoadCancellation),
    Streaming(AudioFileStreaming),
}

pub struct StreamingRequest {
    initial_response: Option<AudioBodyReader<Incoming>>,
    offset: usize,
    length: usize,
}

#[derive(Debug)]
pub enum StreamLoaderCommand {
    Fetch(Range), // signal the stream loader to fetch a range of the file
    Close,        // terminate and don't load any more data
}

#[derive(Clone)]
pub struct StreamLoaderController {
    cancellation: Option<LoadCancellation>,
    channel_tx: Option<mpsc::UnboundedSender<StreamLoaderCommand>>,
    stream_shared: Option<Arc<AudioFileShared>>,
    file_size: usize,
}

impl StreamLoaderController {
    pub fn load_cancellation(&self) -> Option<LoadCancellation> {
        self.cancellation.clone()
    }
    pub fn len(&self) -> usize {
        self.file_size
    }

    pub fn is_empty(&self) -> bool {
        self.file_size == 0
    }

    pub fn range_available(&self, range: Range) -> bool {
        if let Some(ref shared) = self.stream_shared {
            let download_status = shared
                .download_status
                .lock()
                .expect(DOWNLOAD_STATUS_POISON_MSG);

            range.length
                <= download_status
                    .downloaded
                    .contained_length_from_value(range.start)
        } else {
            range.length <= self.len() - range.start
        }
    }

    pub fn range_to_end_available(&self) -> bool {
        match self.stream_shared {
            Some(ref shared) => {
                let read_position = shared.read_position();
                self.range_available(Range::new(read_position, self.len() - read_position))
            }
            None => true,
        }
    }

    pub fn ping_time(&self) -> Option<Duration> {
        self.stream_shared.as_ref().map(|shared| shared.ping_time())
    }

    fn send_stream_loader_command(&self, command: StreamLoaderCommand) {
        if let Some(ref channel) = self.channel_tx {
            // Ignore the error in case the channel has been closed already.
            // This means that the file was completely downloaded.
            let _ = channel.send(command);
        }
    }

    pub fn fetch(&self, range: Range) {
        if self
            .cancellation
            .as_ref()
            .is_some_and(LoadCancellation::is_cancelled)
        {
            return;
        }
        // signal the stream loader to fetch a range of the file
        self.send_stream_loader_command(StreamLoaderCommand::Fetch(range));
    }

    pub fn fetch_blocking(&self, mut range: Range) -> AudioFileResult {
        if let Some(cancel) = &self.cancellation {
            cancel.check()?;
        }
        // signal the stream loader to tech a range of the file and block until it is loaded.

        // ensure the range is within the file's bounds.
        if range.start >= self.len() {
            range.length = 0;
        } else if range.end() > self.len() {
            range.length = self.len() - range.start;
        }

        self.fetch(range);

        if let Some(ref shared) = self.stream_shared {
            let mut download_status = shared
                .download_status
                .lock()
                .expect(DOWNLOAD_STATUS_POISON_MSG);
            let download_timeout = AudioFetchParams::get().download_timeout;

            while range.length
                > download_status
                    .downloaded
                    .contained_length_from_value(range.start)
            {
                shared.cancellation.check()?;
                let (new_download_status, wait_result) = shared
                    .cond
                    .wait_timeout(download_status, download_timeout)
                    .expect(DOWNLOAD_STATUS_POISON_MSG);

                download_status = new_download_status;
                shared.cancellation.check()?;
                if wait_result.timed_out() {
                    return Err(AudioFileError::WaitTimeout.into());
                }

                if range.length
                    > (download_status
                        .downloaded
                        .union(&download_status.requested)
                        .contained_length_from_value(range.start))
                {
                    // For some reason, the requested range is neither downloaded nor requested.
                    // This could be due to a network error. Request it again.
                    self.fetch(range);
                }
            }
        }

        if let Some(cancel) = &self.cancellation {
            cancel.check()?;
        }
        Ok(())
    }

    pub fn fetch_next_and_wait(
        &self,
        request_length: usize,
        wait_length: usize,
    ) -> AudioFileResult {
        if let Some(cancel) = &self.cancellation {
            cancel.check()?;
        }
        match self.stream_shared {
            Some(ref shared) => {
                let start = shared.read_position();

                let request_range = Range {
                    start,
                    length: request_length,
                };
                self.fetch(request_range);

                let wait_range = Range {
                    start,
                    length: wait_length,
                };
                self.fetch_blocking(wait_range)
            }
            None => Ok(()),
        }
    }

    pub fn set_random_access_mode(&self) {
        // optimise download strategy for random access
        if let Some(ref shared) = self.stream_shared {
            shared.set_download_streaming(false)
        }
    }

    pub fn set_stream_mode(&self) {
        // optimise download strategy for streaming
        if let Some(ref shared) = self.stream_shared {
            shared.set_download_streaming(true);
            if diagnostics() {
                let (offset, ready, requested) = shared.coverage();
                librespot_core::disc_eprintln!(
                    "{{\"event\":\"disc_audio_buffer_v1\",\"offset\":{},\"ready\":{},\"requested\":{},\"bytes_per_second\":{}}}",
                    offset, ready, requested, shared.bytes_per_second
                );
            }
        }
    }

    pub fn close(&self) {
        if let Some(cancel) = &self.cancellation {
            cancel.cancel();
        }
        // terminate stream loading and don't load any more data for this file.
        self.send_stream_loader_command(StreamLoaderCommand::Close);
    }

    pub fn from_local_file(file_size: u64) -> Self {
        Self {
            cancellation: None,
            channel_tx: None,
            stream_shared: None,
            file_size: file_size as usize,
        }
    }

    pub fn from_cancellable_local_file(file_size: u64, cancellation: LoadCancellation) -> Self {
        Self { cancellation: Some(cancellation), ..Self::from_local_file(file_size) }
    }
}

pub struct AudioFileStreaming {
    wait_reports: u8,
    read_file: ScratchFile,
    position: u64,
    stream_loader_command_tx: mpsc::UnboundedSender<StreamLoaderCommand>,
    shared: Arc<AudioFileShared>,
}

struct AudioFileDownloadStatus {
    requested: RangeSet,
    downloaded: RangeSet,
}

struct AudioFileShared {
    cancellation: LoadCancellation,
    cdn_url: String,
    file_size: usize,
    bytes_per_second: usize,
    cond: Condvar,
    download_status: Mutex<AudioFileDownloadStatus>,
    download_streaming: AtomicBool,
    download_slots: Semaphore,
    ping_time_ms: AtomicUsize,
    read_position: AtomicUsize,
    throughput: AtomicUsize,
}

impl AudioFileShared {
    // Bytes the decoder can read without crossing a hole. Total bytes in the
    // scratch file can overstate this, especially after a random access read.
    fn coverage(&self) -> (usize, usize, usize) {
        let status = self.download_status.lock().expect(DOWNLOAD_STATUS_POISON_MSG);
        let offset = self.read_position();
        (offset, status.downloaded.contained_length_from_value(offset),
         status.requested.contained_length_from_value(offset))
    }

    fn is_download_streaming(&self) -> bool {
        self.download_streaming.load(Ordering::Acquire)
    }

    fn set_download_streaming(&self, streaming: bool) {
        self.download_streaming.store(streaming, Ordering::Release)
    }

    fn ping_time(&self) -> Duration {
        let ping_time_ms = self.ping_time_ms.load(Ordering::Acquire);
        if ping_time_ms > 0 {
            Duration::from_millis(ping_time_ms as u64)
        } else {
            AudioFetchParams::get().initial_ping_time_estimate
        }
    }

    fn set_ping_time(&self, duration: Duration) {
        self.ping_time_ms
            .store(duration.as_millis() as usize, Ordering::Release)
    }

    fn throughput(&self) -> usize {
        self.throughput.load(Ordering::Acquire)
    }

    fn set_throughput(&self, throughput: usize) {
        self.throughput.store(throughput, Ordering::Release)
    }

    fn read_position(&self) -> usize {
        self.read_position.load(Ordering::Acquire)
    }

    fn set_read_position(&self, position: u64) {
        self.read_position
            .store(position as usize, Ordering::Release)
    }
}

/// A storage lookup owns no scratch reservation, download task or media request.
/// Keep the location coupled to its original session and file until admission.
pub struct ResolvedAudioFile<'a> {
    session: &'a Session,
    file_id: FileId,
    location: Location,
}

enum Location {
    Cached(fs::File),
    Remote(CdnUrl),
}

impl AudioFile {
    pub async fn resolve(session: &Session, file_id: FileId) -> Result<ResolvedAudioFile<'_>, Error> {
        let location = match session.cache().and_then(|cache| cache.file(file_id)) {
            Some(file) => Location::Cached(file),
            None => Location::Remote(CdnUrl::new(file_id).resolve_audio(session).await?),
        };
        Ok(ResolvedAudioFile { session, file_id, location })
    }

    pub async fn open(
        session: &Session,
        file_id: FileId,
        bytes_per_second: usize,
    ) -> Result<AudioFile, Error> {
        Self::resolve(session, file_id).await?
            .open_inner(bytes_per_second, LoadCancellation::new(), false).await
    }

    pub async fn open_cancellable(
        session: &Session,
        file_id: FileId,
        bytes_per_second: usize,
        cancel: LoadCancellation,
    ) -> Result<AudioFile, Error> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(AudioFileError::Cancelled.into()),
            result = async {
                cancel.check()?;
                Self::resolve(session, file_id).await?
                    .open_inner(bytes_per_second, cancel.clone(), true).await
            } => result,
        }
    }
}

impl ResolvedAudioFile<'_> {
    pub fn file_id(&self) -> FileId { self.file_id }

    pub async fn open(self, bytes_per_second: usize, cancel: LoadCancellation) -> Result<AudioFile, Error> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(AudioFileError::Cancelled.into()),
            result = self.open_inner(bytes_per_second, cancel.clone(), true) => result,
        }
    }

    async fn open_inner(
        self,
        bytes_per_second: usize,
        cancel: LoadCancellation,
        cancellable: bool,
    ) -> Result<AudioFile, Error> {
        cancel.check()?;
        let Self { session, file_id, location } = self;
        let cdn_url = match location {
            Location::Cached(file) => {
                debug!("File {file_id} already in cache");
                return Ok(if cancellable {
                    AudioFile::CachedCancellable(file, cancel)
                } else {
                    AudioFile::Cached(file)
                });
            }
            Location::Remote(url) => url,
        };

        debug!("Downloading file {file_id}");

        let (complete_tx, complete_rx) = oneshot::channel();

        let streaming = AudioFileStreaming::open_cancellable(
            session.clone(),
            cdn_url,
            complete_tx,
            bytes_per_second,
            cancel,
        );

        let session_ = session.clone();
        session.spawn(complete_rx.map_ok(move |mut file| {
            debug!("Downloading file {file_id} complete");

            if let Some(cache) = session_.cache() {
                if let Some(cache_id) = cache.file_path(file_id) {
                    if let Err(e) = cache.save_file(file_id, &mut file) {
                        error!("Error caching file {file_id} to {cache_id:?}: {e}");
                    } else {
                        debug!("File {file_id} cached to {cache_id:?}");
                    }
                }
            }
        }));

        Ok(AudioFile::Streaming(streaming.await?))
    }
}

impl AudioFile {
    pub fn get_stream_loader_controller(&self) -> Result<StreamLoaderController, Error> {
        match self {
            AudioFile::Streaming(stream) => stream.shared.cancellation.check()?,
            AudioFile::CachedCancellable(_, cancel) => cancel.check()?,
            AudioFile::Cached(_) => {}
        }
        let controller = match self {
            AudioFile::Streaming(stream) => StreamLoaderController {
                cancellation: Some(stream.shared.cancellation.clone()),
                channel_tx: Some(stream.stream_loader_command_tx.clone()),
                stream_shared: Some(stream.shared.clone()),
                file_size: stream.shared.file_size,
            },
            AudioFile::Cached(file) => StreamLoaderController {
                cancellation: None,
                channel_tx: None,
                stream_shared: None,
                file_size: file.metadata()?.len() as usize,
            },
            AudioFile::CachedCancellable(file, cancel) => StreamLoaderController {
                cancellation: Some(cancel.clone()),
                channel_tx: None,
                stream_shared: None,
                file_size: file.metadata()?.len() as usize,
            },
        };

        Ok(controller)
    }

    pub fn is_cached(&self) -> bool {
        matches!(
            self,
            AudioFile::Cached(_) | AudioFile::CachedCancellable(_, _)
        )
    }
}

impl AudioFileStreaming {
    pub async fn open(
        session: Session,
        file_id: FileId,
        complete_tx: oneshot::Sender<ScratchFile>,
        bytes_per_second: usize,
    ) -> Result<AudioFileStreaming, Error> {
        let cdn_url = CdnUrl::new(file_id).resolve_audio(&session).await?;
        Self::open_cancellable(
            session,
            cdn_url,
            complete_tx,
            bytes_per_second,
            LoadCancellation::new(),
        )
        .await
    }

    async fn open_cancellable(
        session: Session,
        cdn_url: CdnUrl,
        complete_tx: oneshot::Sender<ScratchFile>,
        bytes_per_second: usize,
        cancel: LoadCancellation,
    ) -> Result<AudioFileStreaming, Error> {
        cancel.check()?;

        let mut urls = cdn_url.try_get_urls()?;
        urls.dedup();
        Self::open_urls(session, &urls, complete_tx, bytes_per_second, cancel).await
    }

    async fn open_urls(
        session: Session,
        urls: &[&str],
        complete_tx: oneshot::Sender<ScratchFile>,
        bytes_per_second: usize,
        cancel: LoadCancellation,
    ) -> Result<AudioFileStreaming, Error> {
        let requested = AudioFetchParams::get().initial_size(bytes_per_second);
        let (initial_request, url, file_size) =
            select_initial(&session, &cancel, urls, requested).await?;

        cancel.check()?;
        let shared = Arc::new(AudioFileShared {
            cancellation: cancel.clone(),
            cdn_url: url.to_string(),
            file_size,
            bytes_per_second,
            cond: Condvar::new(),
            download_status: Mutex::new(AudioFileDownloadStatus {
                requested: RangeSet::new(),
                downloaded: RangeSet::new(),
            }),
            download_streaming: AtomicBool::new(false),
            download_slots: Semaphore::new(1),
            ping_time_ms: AtomicUsize::new(0),
            read_position: AtomicUsize::new(0),
            throughput: AtomicUsize::new(0),
        });

        cancel.register(&shared);
        cancel.check()?;
        let (write_file, read_file) =
            create_audio_spool(file_size as u64, &session.config().tmp_dir).map_err(|error| {
                if crate::scratch::is_refusal(&error) {
                    librespot_core::disc_println!("{{\"event\":\"disc_scratch_refused_v1\",\"stage\":\"exact\",\"bytes\":{},\"format\":{},\"mem_available\":{},\"errno\":{}}}",
                        file_size, bytes_per_second * 8 / 1024,
                        crate::scratch::available_bytes().unwrap_or(0), error.raw_os_error().unwrap_or(0));
                }
                error
            })?;

        let (stream_loader_command_tx, stream_loader_command_rx) =
            mpsc::unbounded_channel::<StreamLoaderCommand>();

        cancel.check()?;
        session.spawn(audio_file_fetch(
            session.clone(),
            shared.clone(),
            initial_request,
            write_file,
            stream_loader_command_rx,
            complete_tx,
        ));

        cancel.check()?;
        Ok(AudioFileStreaming {
            wait_reports: if diagnostics() { 8 } else { 0 },
            read_file,
            position: 0,
            stream_loader_command_tx,
            shared,
        })
    }
}

// The first valid range with data wins. A healthy edge is the only one contacted.
// After the normal ping ceiling, keep the original request alive alongside
// one alternative. No detached task, and no spool until a response wins.
async fn first_cdn_response<'a, T, F>(
    urls: &[&'a str],
    mut request: impl FnMut(&'a str) -> F,
) -> Result<T, Error>
where
    F: Future<Output = Result<Option<T>, Error>>,
{
    let mut edges = urls.iter().copied();
    let grace = AudioFetchParams::get().maximum_assumed_ping_time;
    while let Some(url) = edges.next() {
        let primary = request(url);
        tokio::pin!(primary);
        let response = match tokio::time::timeout(grace, &mut primary).await {
            Ok(result) => result?,
            Err(_) => match edges.next() {
                None => primary.await?,
                Some(url) => {
                    let alternative = request(url);
                    tokio::pin!(alternative);
                    tokio::select! {
                        biased;
                        result = &mut primary => match result? {
                            Some(value) => Some(value),
                            None => alternative.await?,
                        },
                        result = &mut alternative => match result {
                            Ok(Some(value)) => Some(value),
                            Ok(None) => primary.await?,
                            // An alternative's cooldown prevents new requests.
                            // The original request was already in flight.
                            Err(error) if error.kind == librespot_core::error::ErrorKind::ResourceExhausted => {
                                return primary.await?.ok_or(error);
                            }
                            Err(error) => return Err(error),
                        },
                    }
                }
            },
        };
        if let Some(value) = response {
            return Ok(value);
        }
    }
    Err(Error::unavailable("no usable audio response"))
}

async fn select_initial<'a>(
    session: &Session,
    cancel: &LoadCancellation,
    urls: &[&'a str],
    requested: usize,
) -> Result<(StreamingRequest, &'a str, usize), Error> {
    let mut attempts = 0;
    let (request, url, size, body_wait) = first_cdn_response(urls, |url| {
        attempts += 1;
        initial_stream(session, cancel, url, requested, urls.len() > 1)
    }).await?;
    if diagnostics() {
        let winner = urls.iter().position(|value| *value == url).map_or(0, |i| i + 1);
        let ms = body_wait.map_or_else(|| "null".to_owned(), |duration| duration.as_millis().to_string());
        librespot_core::disc_eprintln!(
            "{{\"event\":\"disc_initial_range_v1\",\"edges\":{},\"attempts\":{},\"winner\":{},\"first_data_ms\":{}}}",
            urls.len(), attempts, winner, ms
        );
    }
    Ok((request, url, size))
}

// Missing, malformed or failed responses are local to one edge. Cancellation
// and explicit service throttling end the whole selection.
async fn initial_stream<'a>(
    session: &Session,
    cancel: &LoadCancellation,
    url: &'a str,
    requested: usize,
    competing: bool,
) -> Result<Option<(StreamingRequest, &'a str, usize, Option<Duration>)>, Error> {
    cancel.check()?;
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(AudioFileError::Cancelled.into()),
        // The response budget includes the first nonempty data frame.
        result = tokio::time::timeout(Duration::from_secs(10), initial_range(session, url, requested, competing)) =>
            result.unwrap_or(Ok(None)),
    }
}

async fn initial_range<'a>(
    session: &Session,
    url: &'a str,
    requested: usize,
    competing: bool,
) -> Result<Option<(StreamingRequest, &'a str, usize, Option<Duration>)>, Error> {
    let mut streamer = match session.spclient().stream_from_cdn(url, 0, requested) {
        Ok(streamer) => streamer,
        Err(error) if error.kind == librespot_core::error::ErrorKind::ResourceExhausted => {
            return Err(error);
        }
        Err(_) => return Ok(None),
    };
    let Some(Ok(response)) = streamer.next().await else {
        return Ok(None);
    };
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        let uri: hyper::Uri = url.parse()?;
        let retry_after = session.http_client().record_throttle(
            uri.host().unwrap_or_default(), response.headers(),
        );
        return Err(librespot_core::http_client::HttpClientError::RateLimited { retry_after }.into());
    }
    let Ok((upper_bound, file_size)) = initial_cdn_range(&response, requested) else {
        return Ok(None);
    };
    let reader = AudioBodyReader::new(response.into_body(), upper_bound + 1,
        AudioFetchParams::get().download_timeout);
    // With only one edge there is no race. Keep its first read in the
    // receiver so the ordinary one-shot reconnect also covers byte zero.
    let (reader, body_wait) = if competing {
        let start = std::time::Instant::now();
        let Ok(reader) = reader.prime().await else { return Ok(None); };
        (reader, Some(start.elapsed()))
    } else {
        (reader, None)
    };
    let request = StreamingRequest {
        initial_response: Some(reader),
        offset: 0,
        length: upper_bound + 1,
    };
    Ok(Some((request, url, file_size, body_wait)))
}

// Validate each edge before committing to its response body. Transport
// success alone can still be a CDN error page or the wrong byte range.
fn initial_cdn_range<B>(response: &Response<B>, requested: usize) -> Result<(usize, usize), Error> {
    let code = response.status();
    if code != StatusCode::PARTIAL_CONTENT {
        return Err(AudioFileError::StatusCode(code).into());
    }

    let header_value = response
        .headers()
        .get(CONTENT_RANGE)
        .ok_or(AudioFileError::Header)?;
    let (upper_bound, file_size) = parse_initial_range(header_value.to_str()?)?;
    if upper_bound + 1 > requested {
        return Err(Error::data_loss(
            "initial audio range exceeds requested length",
        ));
    }

    Ok((upper_bound, file_size))
}

pub fn parse_initial_range(value: &str) -> Result<(usize, usize), Error> {
    let (start, end, size) = parse_audio_range(value)?;
    if start != 0 {
        return Err(Error::data_loss("initial audio range must start at zero"));
    }
    Ok((end, size))
}

pub fn parse_audio_range(value: &str) -> Result<(usize, usize, usize), Error> {
    let parsed = value
        .strip_prefix("bytes ")
        .and_then(|range| range.split_once('/'))
        .and_then(|(range, size)| {
            let (start, end) = range.split_once('-')?;
            let decimal = |s: &str| {
                if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
                    s.parse::<usize>().ok()
                } else {
                    None
                }
            };
            Some((decimal(start)?, decimal(end)?, decimal(size)?))
        });
    match parsed {
        Some((start, end, size)) if start <= end && end < size && end < usize::MAX => {
            Ok((start, end, size))
        }
        _ => Err(Error::data_loss("invalid audio Content-Range")),
    }
}

fn diagnostics() -> bool {
    std::env::var_os("DISC_PLAYBACK_DIAGNOSTIC").as_deref() == Some(std::ffi::OsStr::new("1"))
}

fn wait_report(left: &mut u8, wait: Duration, offset: usize, ready: usize, streaming: bool) -> Option<String> {
    if *left == 0 || wait < Duration::from_millis(20) {
        return None;
    }
    *left -= 1;
    Some(format!(
        "{{\"event\":\"disc_audio_wait_v1\",\"streaming\":{streaming},\"offset\":{offset},\"ready\":{ready},\"wait_us\":{}}}",
        wait.as_micros()
    ))
}

impl Read for AudioFileStreaming {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.shared.cancellation.check_io()?;
        let offset = self.position as usize;

        if offset >= self.shared.file_size {
            return Ok(0);
        }

        let length = min(output.len(), self.shared.file_size - offset);
        if length == 0 {
            return Ok(0);
        }

        let read_ahead_during_playback = AudioFetchParams::get().read_ahead_during_playback;
        let length_to_request = if self.shared.is_download_streaming() {
            let length_to_request = length
                + (read_ahead_during_playback.as_secs_f32() * self.shared.bytes_per_second as f32)
                    as usize;

            // Due to the read-ahead stuff, we potentially request more than the actual request demanded.
            min(length_to_request, self.shared.file_size - offset)
        } else {
            length
        };

        let mut status = self
            .shared
            .download_status
            .lock()
            .expect(DOWNLOAD_STATUS_POISON_MSG);
        // The common sequential read already has a whole window on disk
        // or in flight. Only build a list of gaps for a partial window.
        let mut available = status.downloaded.contained_length_from_value(offset);
        if available < length_to_request
            && status.requested.contained_length_from_value(offset) < length_to_request
        {
            let mut gaps = RangeSet::new();
            gaps.add_range(&Range::new(offset, length_to_request));
            gaps.subtract_range_set(&status.downloaded);
            gaps.subtract_range_set(&status.requested);

            for &range in gaps.iter() {
                self.shared.cancellation.check_io()?;
                self.stream_loader_command_tx
                    .send(StreamLoaderCommand::Fetch(range))
                    .map_err(|err| io::Error::new(io::ErrorKind::BrokenPipe, err))?;
            }
        }

        let mut wait_started = None;
        if available == 0 {
            // All ranges share this condition variable. Only the requested
            // offset becoming readable can satisfy this wait. Other traffic
            // and spurious wakes must not renew the stall budget.
            if self.wait_reports != 0 {
                wait_started = Some(std::time::Instant::now());
            }
            let (updated, wait) = self
                .shared
                .cond
                .wait_timeout_while(status, AudioFetchParams::get().download_timeout, |s| {
                    !self.shared.cancellation.is_cancelled() && !s.downloaded.contains(offset)
                })
                .expect(DOWNLOAD_STATUS_POISON_MSG);
            self.shared.cancellation.check_io()?;
            if wait.timed_out() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    Error::deadline_exceeded(AudioFileError::WaitTimeout),
                ));
            }
            status = updated;
            available = status.downloaded.contained_length_from_value(offset);
        }
        drop(status);
        if let Some(start) = wait_started {
            if let Some(line) = wait_report(&mut self.wait_reports, start.elapsed(), offset, available,
                                            self.shared.is_download_streaming()) {
                librespot_core::disc_eprintln!("{}", line);
            }
        }
        self.shared.cancellation.check_io()?;
        // ScratchFile reopens the reader independently of the writer.
        // Only our own Read and Seek operations move this cursor.
        let read_len = self.read_file.read(&mut output[..min(length, available)])?;
        self.shared.cancellation.check_io()?;
        self.position += read_len as u64;
        self.shared.set_read_position(self.position);
        self.shared.cancellation.record_read(read_len);

        Ok(read_len)
    }
}

impl Seek for AudioFileStreaming {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.shared.cancellation.check_io()?;
        if pos == SeekFrom::Current(0) || pos == SeekFrom::Start(self.position) {
            return Ok(self.position);
        }

        // ScratchFile resolves relative offsets with checked arithmetic
        // and rejects seeks outside the file before moving the cursor.
        self.position = self.read_file.seek(pos)?;
        self.shared.cancellation.check_io()?;
        self.shared.set_read_position(self.position);
        Ok(self.position)
    }
}

impl Read for AudioFile {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        match *self {
            AudioFile::Cached(ref mut file) => file.read(output),
            AudioFile::CachedCancellable(ref mut file, ref cancel) => {
                cancel.check_io()?;
                let bytes = file.read(output)?;
                cancel.check_io()?;
                cancel.record_read(bytes);
                Ok(bytes)
            }
            AudioFile::Streaming(ref mut file) => file.read(output),
        }
    }
}

impl Seek for AudioFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match *self {
            AudioFile::Cached(ref mut file) => file.seek(pos),
            AudioFile::CachedCancellable(ref mut file, ref cancel) => {
                cancel.check_io()?;
                let position = file.seek(pos)?;
                cancel.check_io()?;
                Ok(position)
            }
            AudioFile::Streaming(ref mut file) => file.seek(pos),
        }
    }
}

/// Network-free qualification of the actual streaming Read/Seek/wait paths.
/// Every spawned OS worker is joined; timing thresholds distinguish cancellation
/// from the existing eight-second download timeout, not hardware performance.
pub fn cancellation_fixture_checks() -> Result<u32, Error> {
    use std::{path::Path, sync::mpsc as std_mpsc, thread, time::Instant};
    fn failed() -> Error {
        Error::internal("audio_cancellation_fixture_failed")
    }
    fn check(value: bool, checks: &mut u32) -> Result<(), Error> {
        if !value {
            return Err(failed());
        }
        *checks += 1;
        Ok(())
    }
    fn stream(
        cancel: &LoadCancellation,
    ) -> Result<
        (
            AudioFileStreaming,
            StreamLoaderController,
            mpsc::UnboundedReceiver<StreamLoaderCommand>,
        ),
        Error,
    > {
        let shared = Arc::new(AudioFileShared {
            cancellation: cancel.clone(),
            cdn_url: "SYNTHETIC-NO-NETWORK".into(),
            file_size: 16,
            bytes_per_second: 16,
            cond: Condvar::new(),
            download_status: Mutex::new(AudioFileDownloadStatus {
                requested: RangeSet::new(),
                downloaded: RangeSet::new(),
            }),
            download_streaming: AtomicBool::new(false),
            download_slots: Semaphore::new(1),
            ping_time_ms: AtomicUsize::new(0),
            read_position: AtomicUsize::new(0),
            throughput: AtomicUsize::new(0),
        });
        cancel.register(&shared);
        let (write_file, read_file) = create_audio_spool(16, Path::new("/scratch"))?;
        drop(write_file);
        let (tx, rx) = mpsc::unbounded_channel();
        let controller = StreamLoaderController {
            cancellation: Some(cancel.clone()),
            channel_tx: Some(tx.clone()),
            stream_shared: Some(shared.clone()),
            file_size: 16,
        };
        Ok((
            AudioFileStreaming {
                wait_reports: 0,
                read_file,
                position: 0,
                stream_loader_command_tx: tx,
                shared,
            },
            controller,
            rx,
        ))
    }
    fn wait_fetch(rx: &mut mpsc::UnboundedReceiver<StreamLoaderCommand>) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match rx.try_recv() {
                Ok(StreamLoaderCommand::Fetch(_)) => return true,
                Ok(StreamLoaderCommand::Close) | Err(mpsc::error::TryRecvError::Disconnected) => {
                    return false;
                }
                Err(mpsc::error::TryRecvError::Empty) => {}
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
    let mut checks = 0;
    for _ in 0..8 {
        let cancel = LoadCancellation::new();
        let weak = cancel.downgrade();
        cancel.cancel();
        let (mut file, controller, _rx) = stream(&cancel)?;
        let mut bytes = [0xa5; 8];
        check(
            file.read(&mut bytes)
                .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionAborted),
            &mut checks,
        )?;
        check(bytes == [0xa5; 8], &mut checks)?;
        check(
            file.seek(SeekFrom::Start(0))
                .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionAborted),
            &mut checks,
        )?;
        check(
            controller
                .fetch_blocking(Range::new(0, 8))
                .is_err_and(|error| {
                    matches!(
                        error.error.downcast_ref::<AudioFileError>(),
                        Some(AudioFileError::Cancelled)
                    )
                }),
            &mut checks,
        )?;
        drop(file);
        drop(controller);
        drop(cancel);
        check(weak.upgrade().is_none(), &mut checks)?;
    }
    for fetch_only in [false, true] {
        for close_controller in [false, true] {
            for _ in 0..4 {
                let cancel = LoadCancellation::new();
                let (mut file, controller, mut rx) = stream(&cancel)?;
                let shared = file.shared.clone();
                let worker_controller = controller.clone();
                let (done_tx, done_rx) = std_mpsc::channel();
                let worker = thread::spawn(move || {
                    let stopped = if fetch_only {
                        worker_controller
                            .fetch_blocking(Range::new(0, 8))
                            .is_err_and(|error| {
                                matches!(
                                    error.error.downcast_ref::<AudioFileError>(),
                                    Some(AudioFileError::Cancelled)
                                )
                            })
                    } else {
                        let mut bytes = [0xa5; 8];
                        file.read(&mut bytes)
                            .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionAborted)
                            && bytes == [0xa5; 8]
                    };
                    let _ = done_tx.send(stopped);
                    stopped
                });
                let saw_fetch = wait_fetch(&mut rx);
                // Fetch is sent under the real Read/wait mutex. Acquiring it
                // here proves that the worker released it to Condvar::wait.
                let waiting = if saw_fetch {
                    let guard = shared
                        .download_status
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    let empty = guard.downloaded.contained_length_from_value(0) == 0;
                    drop(guard);
                    empty
                } else {
                    false
                };
                let start = Instant::now();
                if close_controller {
                    controller.close();
                } else {
                    cancel.cancel();
                }
                let prompt = done_rx
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap_or(false);
                let joined = worker.join().map_err(|_| failed())?;
                check(saw_fetch && waiting, &mut checks)?;
                check(
                    prompt && joined && start.elapsed() < Duration::from_secs(2),
                    &mut checks,
                )?;
                check(cancel.is_cancelled(), &mut checks)?;
                drop(rx);
                drop(controller);
                drop(shared);
            }
        }
    }
    // Race cancellation with a reader contending for its held wait mutex.
    // Cancellation is published while the mutex remains held, before any wake.
    // Read may observe it at its initial check or after acquiring the mutex.
    for _ in 0..8 {
        let cancel = LoadCancellation::new();
        let (mut file, controller, rx) = stream(&cancel)?;
        let shared = file.shared.clone();
        let held = shared
            .download_status
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let (started_tx, started_rx) = std_mpsc::channel();
        let reader = thread::spawn(move || {
            let _ = started_tx.send(());
            let mut bytes = [0xa5; 8];
            file.read(&mut bytes)
                .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionAborted)
                && bytes == [0xa5; 8]
        });
        let started = started_rx.recv_timeout(Duration::from_secs(2)).is_ok();
        let sender = cancel.clone();
        let cancelling = thread::spawn(move || sender.cancel());
        let deadline = Instant::now() + Duration::from_secs(2);
        while !cancel.is_cancelled() && Instant::now() < deadline {
            thread::yield_now();
        }
        let observed = cancel.is_cancelled();
        drop(held);
        cancelling.join().map_err(|_| failed())?;
        let joined = reader.join().map_err(|_| failed())?;
        check(started && observed && joined, &mut checks)?;
        drop(rx);
        drop(controller);
        drop(shared);
    }
    // Cached cancellable I/O keeps the legacy Cached(File) variant intact.
    // This synthetic unlinked regular file tests pre/post-check dispatch, not
    // interruption of a filesystem syscall already in progress.
    {
        use std::io::Write;
        let cancel = LoadCancellation::new();
        let mut cached = tempfile::tempfile()?;
        cached.write_all(&[0x5a; 8])?;
        cached.rewind()?;
        let mut file = AudioFile::CachedCancellable(cached, cancel.clone());
        check(file.is_cached(), &mut checks)?;
        let controller = file.get_stream_loader_controller()?;
        let mut bytes = [0; 1];
        check(
            file.read(&mut bytes).is_ok_and(|read| read == 1) && bytes == [0x5a],
            &mut checks,
        )?;
        controller.close();
        check(
            file.read(&mut bytes)
                .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionAborted),
            &mut checks,
        )?;
        check(
            file.seek(SeekFrom::Start(0))
                .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionAborted),
            &mut checks,
        )?;
        check(
            controller
                .fetch_blocking(Range::new(0, 1))
                .is_err_and(|error| {
                    matches!(
                        error.error.downcast_ref::<AudioFileError>(),
                        Some(AudioFileError::Cancelled)
                    )
                }),
            &mut checks,
        )?;
        check(file.get_stream_loader_controller().is_err(), &mut checks)?;
    }
    // The async wait API wakes every waiter, including cancel-before-poll.
    let async_checks = thread::spawn(|| -> Result<u32, Error> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(|_| failed())?;
        runtime.block_on(async {
            let mut checks = 0;
            for already_cancelled in [false, true] {
                for _ in 0..8 {
                    let cancel = LoadCancellation::new();
                    if already_cancelled {
                        cancel.cancel();
                    }
                    let first = cancel.clone();
                    let second = cancel.clone();
                    let first = tokio::spawn(async move {
                        first.cancelled().await;
                    });
                    let second = tokio::spawn(async move {
                        second.cancelled().await;
                    });
                    tokio::task::yield_now().await;
                    cancel.cancel();
                    let one = tokio::time::timeout(Duration::from_secs(2), first)
                        .await
                        .is_ok_and(|result| result.is_ok());
                    let two = tokio::time::timeout(Duration::from_secs(2), second)
                        .await
                        .is_ok_and(|result| result.is_ok());
                    check(one && two, &mut checks)?;
                }
            }
            Ok(checks)
        })
    })
    .join()
    .map_err(|_| failed())??;
    checks += async_checks;
    Ok(checks)
}

#[cfg(feature = "loopback-fixture")]
impl AudioFile {
    // A playback test owns the listener. Keep the address fixed to
    // loopback and construct an unauthenticated session for each run.
    #[doc(hidden)]
    pub async fn loopback_fixture(
        port: u16,
        bytes_per_second: usize,
    ) -> Result<(Self, oneshot::Receiver<ScratchFile>), Error> {
        let (tx, rx) = oneshot::channel();
        let url = format!("http://127.0.0.1:{port}/fixture");
        let stream = AudioFileStreaming::open_urls(
            Session::new(Default::default(), None),
            &[&url],
            tx,
            bytes_per_second,
            LoadCancellation::new(),
        ).await?;
        Ok((Self::Streaming(stream), rx))
    }
}

#[cfg(test)]
mod tests;
