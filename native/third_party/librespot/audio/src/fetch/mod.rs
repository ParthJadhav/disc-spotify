mod receive;

use std::{
    cmp::min,
    fs,
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    sync::{Condvar, Mutex},
    time::Duration,
};

use futures_util::{StreamExt, TryFutureExt, future::IntoStream};
use hyper::{Response, StatusCode, body::Incoming, header::CONTENT_RANGE};
use hyper_util::client::legacy::ResponseFuture;

use thiserror::Error;
use tokio::sync::{Notify, Semaphore, mpsc, oneshot};

use librespot_core::{Error, FileId, Session, cdn_url::CdnUrl};

use self::receive::audio_file_fetch;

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

    /// Before playback starts, this many seconds of data must be present.
    /// Note: the calculations are done using the nominal bitrate of the file. The actual amount
    /// of audio data may be larger or smaller.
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

#[derive(Debug)]
pub struct StreamingRequest {
    streamer: IntoStream<ResponseFuture>,
    initial_response: Option<Response<Incoming>>,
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
            shared.set_download_streaming(true)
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
}

pub struct AudioFileStreaming {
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

impl AudioFile {
    /// Read the CDN size headers without consuming the body or creating a spool.
    /// Uses the normal initial range; the HTTP client may receive body bytes
    /// before the response is dropped.
    pub async fn probe_size(session: &Session, file_id: FileId) -> Result<usize, Error> {
        let (_, file_size, initial_request) = initial_audio_request(
            session,
            file_id,
            AudioFetchParams::get().minimum_download_size,
        )
        .await?;
        drop(initial_request);
        Ok(file_size)
    }

    pub async fn open(
        session: &Session,
        file_id: FileId,
        bytes_per_second: usize,
    ) -> Result<AudioFile, Error> {
        Self::open_inner(
            session,
            file_id,
            bytes_per_second,
            LoadCancellation::new(),
            false,
        )
        .await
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
            result = Self::open_inner(session, file_id, bytes_per_second, cancel.clone(), true) => result,
        }
    }

    async fn open_inner(
        session: &Session,
        file_id: FileId,
        bytes_per_second: usize,
        cancel: LoadCancellation,
        cancellable: bool,
    ) -> Result<AudioFile, Error> {
        cancel.check()?;
        if let Some(file) = session.cache().and_then(|cache| cache.file(file_id)) {
            debug!("File {file_id} already in cache");
            cancel.check()?;
            return Ok(if cancellable {
                AudioFile::CachedCancellable(file, cancel)
            } else {
                AudioFile::Cached(file)
            });
        }

        debug!("Downloading file {file_id}");

        let (complete_tx, complete_rx) = oneshot::channel();

        let streaming = AudioFileStreaming::open_cancellable(
            session.clone(),
            file_id,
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
        Self::open_cancellable(
            session,
            file_id,
            complete_tx,
            bytes_per_second,
            LoadCancellation::new(),
        )
        .await
    }

    async fn open_cancellable(
        session: Session,
        file_id: FileId,
        complete_tx: oneshot::Sender<ScratchFile>,
        bytes_per_second: usize,
        cancel: LoadCancellation,
    ) -> Result<AudioFileStreaming, Error> {
        cancel.check()?;
        let (cdn_url, file_size, initial_request) = initial_audio_request(
            &session,
            file_id,
            AudioFetchParams::get().minimum_download_size,
        )
        .await?;

        cancel.check()?;
        let shared = Arc::new(AudioFileShared {
            cancellation: cancel.clone(),
            cdn_url,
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
            create_audio_spool(file_size as u64, &session.config().tmp_dir)?;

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
            read_file,
            position: 0,
            stream_loader_command_tx,
            shared,
        })
    }
}

async fn initial_audio_request(
    session: &Session,
    file_id: FileId,
    request_length: usize,
) -> Result<(String, usize, StreamingRequest), Error> {
    if request_length == 0 {
        return Err(Error::invalid_argument(
            "initial audio range must be nonempty",
        ));
    }
    let cdn_url = CdnUrl::new(file_id).resolve_audio(session).await?;
    let urls = cdn_url.try_get_urls()?;
    for url in &urls {
        // A short file may return fewer bytes than requested, still with 206.
        let mut streamer = session.spclient().stream_from_cdn(*url, 0, request_length)?;
        let response = tokio::time::timeout(Duration::from_secs(10), streamer.next())
            .await
            .map_err(|_| AudioFileError::WaitTimeout.into())
            .and_then(|x| x.ok_or_else(|| AudioFileError::NoData.into()))
            .and_then(|x| x.map_err(Error::from));
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                warn!("Fetching {url} failed with error {error:?}, trying next");
                continue;
            }
        };
        trace!("Streaming from {url}");
        let (length, file_size) = initial_response_range(&response, request_length)?;
        return Ok((
            url.to_string(),
            file_size,
            StreamingRequest {
                streamer,
                initial_response: Some(response),
                offset: 0,
                length,
            },
        ));
    }
    Err(Error::unavailable(format!(
        "{} URLs failed, none left to try",
        urls.len()
    )))
}

fn initial_response_range<B>(
    response: &Response<B>,
    request_length: usize,
) -> Result<(usize, usize), Error> {
    let code = response.status();
    if code != StatusCode::PARTIAL_CONTENT {
        debug!("Opening audio file expected partial content but got: {code}");
        return Err(AudioFileError::StatusCode(code).into());
    }
    let header_value = response
        .headers()
        .get(CONTENT_RANGE)
        .ok_or(AudioFileError::Header)?;
    let (upper_bound, file_size) = parse_initial_range(header_value.to_str()?)?;
    // parse_initial_range rejects usize::MAX, so this addition cannot overflow.
    let length = upper_bound + 1;
    if length > request_length {
        return Err(Error::data_loss(
            "initial audio range exceeds requested length",
        ));
    }
    Ok((length, file_size))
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

#[cfg(test)]
mod size_probe_tests {
    use super::*;

    fn response(range: &str) -> Response<()> {
        Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(CONTENT_RANGE, range)
            .body(())
            .unwrap()
    }

    #[test]
    fn accepts_initial_range_and_short_file_without_a_body() {
        assert_eq!(
            initial_response_range(&response("bytes 0-65535/40000000"), 65536).unwrap(),
            (65536, 40000000)
        );
        assert_eq!(
            initial_response_range(&response("bytes 0-0/1"), 65536).unwrap(),
            (1, 1)
        );
        assert_eq!(
            initial_response_range(&response("bytes 0-0/40000000"), 1).unwrap(),
            (1, 40000000)
        );
    }

    #[test]
    fn rejects_wrong_status_and_missing_or_nontext_range() {
        let mut wrong_status = response("bytes 0-0/1");
        *wrong_status.status_mut() = StatusCode::OK;
        assert!(initial_response_range(&wrong_status, 65536).is_err());

        let mut missing = response("bytes 0-0/1");
        missing.headers_mut().remove(CONTENT_RANGE);
        assert!(initial_response_range(&missing, 65536).is_err());

        let mut nontext = response("bytes 0-0/1");
        nontext.headers_mut().insert(
            CONTENT_RANGE,
            hyper::header::HeaderValue::from_bytes(b"\xff").unwrap(),
        );
        assert!(initial_response_range(&nontext, 65536).is_err());
    }

    #[test]
    fn rejects_out_of_request_or_invalid_file_bounds() {
        for range in [
            "bytes 1-1/100",
            "bytes 0-65536/100000",
            "bytes 0-99/99",
            "bytes 0-0/0",
            "bytes 0-0/*",
            "bytes 0-0/-1",
        ] {
            assert!(
                initial_response_range(&response(range), 65536).is_err(),
                "{range}"
            );
        }
        assert!(initial_response_range(&response("bytes 0-1/100"), 1).is_err());
        assert!(initial_response_range(&response("bytes 0-0/1"), 0).is_err());
        let overflow = format!("bytes 0-{0}/{0}", usize::MAX);
        assert!(initial_response_range(&response(&overflow), usize::MAX).is_err());
    }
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

        let mut ranges_to_request = RangeSet::new();
        ranges_to_request.add_range(&Range::new(offset, length_to_request));

        let mut download_status = self
            .shared
            .download_status
            .lock()
            .expect(DOWNLOAD_STATUS_POISON_MSG);

        ranges_to_request.subtract_range_set(&download_status.downloaded);
        ranges_to_request.subtract_range_set(&download_status.requested);

        for &range in ranges_to_request.iter() {
            self.shared.cancellation.check_io()?;
            self.stream_loader_command_tx
                .send(StreamLoaderCommand::Fetch(range))
                .map_err(|err| io::Error::new(io::ErrorKind::BrokenPipe, err))?;
        }

        let download_timeout = AudioFetchParams::get().download_timeout;
        while !download_status.downloaded.contains(offset) {
            self.shared.cancellation.check_io()?;
            let (new_download_status, wait_result) = self
                .shared
                .cond
                .wait_timeout(download_status, download_timeout)
                .expect(DOWNLOAD_STATUS_POISON_MSG);

            download_status = new_download_status;
            self.shared.cancellation.check_io()?;
            if wait_result.timed_out() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    Error::deadline_exceeded(AudioFileError::WaitTimeout),
                ));
            }
        }
        let available_length = download_status
            .downloaded
            .contained_length_from_value(offset);

        drop(download_status);
        self.shared.cancellation.check_io()?;
        self.position = self.read_file.seek(SeekFrom::Start(offset as u64))?;
        let read_len = min(length, available_length);
        let read_len = self.read_file.read(&mut output[..read_len])?;
        self.shared.cancellation.check_io()?;
        self.position += read_len as u64;
        self.shared.set_read_position(self.position);

        Ok(read_len)
    }
}

impl Seek for AudioFileStreaming {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.shared.cancellation.check_io()?;
        // If we are already at this position, we don't need to switch download mode.
        // These checks and locks are less expensive than interrupting streaming.
        let current_position = self.position as i64;
        let requested_pos = match pos {
            SeekFrom::Start(pos) => pos as i64,
            SeekFrom::End(pos) => self.shared.file_size as i64 - pos - 1,
            SeekFrom::Current(pos) => current_position + pos,
        };
        if requested_pos == current_position {
            return Ok(current_position as u64);
        }

        // Again if we have already downloaded this part.
        let available = self
            .shared
            .download_status
            .lock()
            .expect(DOWNLOAD_STATUS_POISON_MSG)
            .downloaded
            .contains(requested_pos as usize);

        let mut was_streaming = false;
        if !available {
            // Ensure random access mode if we need to download this part.
            // Checking whether we are streaming now is a micro-optimization
            // to save an atomic load.
            was_streaming = self.shared.is_download_streaming();
            if was_streaming {
                self.shared.set_download_streaming(false);
            }
        }

        self.shared.cancellation.check_io()?;
        self.position = self.read_file.seek(pos)?;
        self.shared.cancellation.check_io()?;
        self.shared.set_read_position(self.position);

        if !available && was_streaming {
            self.shared.set_download_streaming(true);
        }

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
