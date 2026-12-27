use std::{
    cmp::{max, min},
    io::Seek,
    sync::Arc,
    time::{Duration, Instant},
};

use bytes::Bytes;
use futures_util::StreamExt;
use hyper::StatusCode;
use tokio::sync::{mpsc, oneshot};

use librespot_core::{Error, error::ErrorKind, session::Session};

use crate::body::{AUDIO_DATA_QUEUE_CAPACITY, AudioBodyReader};
use crate::range_set::{Range, RangeSet};
use crate::scratch::ScratchFile;

use super::{
    AudioFetchParams, AudioFileError, AudioFileResult, AudioFileShared, StreamLoaderCommand,
    StreamingRequest,
};

struct PartialFileData {
    offset: usize,
    data: Bytes,
}

enum ReceivedData {
    Throughput(usize),
    ResponseTime(Duration),
    Data(PartialFileData),
}

const ONE_SECOND: Duration = Duration::from_secs(1);
const DOWNLOAD_STATUS_POISON_MSG: &str = "audio download status mutex should not be poisoned";

fn bytes_per_second(bytes: usize, elapsed_ms: u128) -> usize {
    // On MIPS the intermediate overflows usize after just over 4 MiB.
    let rate = bytes as u128 * ONE_SECOND.as_millis() / elapsed_ms;
    usize::try_from(rate).unwrap_or(usize::MAX)
}

impl super::AudioFileDownloadStatus {
    fn pending_bytes(&self) -> usize {
        // Requested includes all published data. A failed request removes
        // only its unreceived suffix, leaving even queued chunks counted.
        debug_assert!(self.requested.contains_range_set(&self.downloaded));
        self.requested.len() - self.downloaded.len()
    }
}

// One request owns its entire outstanding range until the worker releases it.
// Only advance past data accepted by the bounded writer queue. Those bytes may
// not yet be visible to readers, but must never be downloaded or queued twice.
async fn request_body(
    session: &Session,
    shared: &AudioFileShared,
    file_data_tx: &mpsc::Sender<ReceivedData>,
    request: &StreamingRequest,
) -> Result<AudioBodyReader<hyper::body::Incoming>, Error> {
    let start = Instant::now();
    // Build after acquiring the slot so queued requests also see any
    // cooldown recorded by the previous response.
    let mut stream = session.spclient().stream_from_cdn(
        shared.cdn_url.as_str(),
        request.offset,
        request.length,
    )?;
    let response = tokio::time::timeout(Duration::from_secs(10), stream.next())
        .await
        .map_err(|_| Error::deadline_exceeded("audio response headers stalled"))?
        .ok_or(AudioFileError::NoData)?
        .map_err(Error::unavailable)?;
    let code = response.status();
    if code != StatusCode::PARTIAL_CONTENT {
        if code == StatusCode::TOO_MANY_REQUESTS {
            let uri: hyper::Uri = shared.cdn_url.parse()?;
            let wait = session
                .http_client()
                .record_throttle(uri.host().unwrap_or_default(), response.headers());
            // Keep the slot until queued reads can try again. Releasing it
            // immediately would discard their reservations during cooldown.
            // The enclosing select still handles cancellation and close.
            drop(response);
            tokio::time::sleep(wait.min(librespot_core::http_client::RATE_LIMIT_MAX_WAIT)).await;
        }
        return Err(AudioFileError::StatusCode(code).into());
    }
    let expected_end = request.offset.checked_add(request.length);
    let range = response
        .headers()
        .get(hyper::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| super::parse_audio_range(v).ok());
    if !matches!(range, Some((start, end, size))
        if start == request.offset && end.checked_add(1) == expected_end && size == shared.file_size)
    {
        return Err(Error::data_loss(
            "audio response range does not match request",
        ));
    }
    let elapsed = start.elapsed();
    if elapsed.as_millis() > 0 {
        file_data_tx
            .send(ReceivedData::ResponseTime(elapsed))
            .await?;
    }
    Ok(AudioBodyReader::new(
        response.into_body(),
        request.length,
        AudioFetchParams::get().download_timeout,
    ))
}

async fn receive_range(
    session: &Session,
    shared: &AudioFileShared,
    file_data_tx: &mpsc::Sender<ReceivedData>,
    request: &mut StreamingRequest,
) -> AudioFileResult {
    let mut reader = match request.initial_response.take() {
        Some(reader) => reader,
        None => request_body(session, shared, file_data_tx, request).await?,
    };
    while let Some(data) = reader.next_chunk().await? {
        let size = data.len();
        let offset = request.offset;
        file_data_tx
            .send(ReceivedData::Data(PartialFileData { offset, data }))
            .await?;
        request.offset += size;
        request.length -= size;
    }
    Ok(())
}

async fn receive_data(
    session: Session,
    shared: Arc<AudioFileShared>,
    file_data_tx: mpsc::Sender<ReceivedData>,
    mut request: StreamingRequest,
) -> AudioFileResult {
    shared.cancellation.check()?;
    let permit = tokio::select! {
        biased;
        _ = shared.cancellation.cancelled() => return Err(AudioFileError::Cancelled.into()),
        _ = file_data_tx.closed() => return Err(AudioFileError::Channel.into()),
        permit = shared.download_slots.acquire() => permit?,
    };

    let start = Instant::now();
    let length = request.length;
    let initial = request.initial_response.is_some();
    let mut retried = false;
    let result = loop {
        let result = tokio::select! {
            biased;
            _ = shared.cancellation.cancelled() => Err(AudioFileError::Cancelled.into()),
            _ = file_data_tx.closed() => Err(AudioFileError::Channel.into()),
            result = receive_range(&session, &shared, &file_data_tx, &mut request) => result,
        };
        // Reconnect once after a transport failure or premature EOF. A bad
        // range, timeout, cancellation or HTTP refusal is never retried here.
        if retried
            || request.length == 0
            || !matches!(&result, Err(error) if error.kind == ErrorKind::Unavailable)
        {
            break result;
        }
        retried = true;
    };
    if request.length > 0 {
        let missing = Range::new(request.offset, request.length);
        let mut status = shared
            .download_status
            .lock()
            .expect(DOWNLOAD_STATUS_POISON_MSG);
        status.requested.subtract_range(&missing);
        shared.cond.notify_all();
    }
    drop(permit);
    if retried && super::diagnostics() {
        librespot_core::disc_eprintln!(
            "{{\"event\":\"disc_audio_range_retry_v1\",\"success\":{}}}",
            result.is_ok()
        );
    }
    result?;
    let elapsed = start.elapsed().as_millis();
    if !initial && elapsed > 0 {
        let throughput = bytes_per_second(length, elapsed);
        file_data_tx
            .send(ReceivedData::Throughput(throughput))
            .await?;
    }
    Ok(())
}

struct AudioFileFetch {
    session: Session,
    shared: Arc<AudioFileShared>,
    output: Option<ScratchFile>,

    file_data_tx: mpsc::Sender<ReceivedData>,
    complete_tx: Option<oneshot::Sender<ScratchFile>>,
    network_response_times: Vec<Duration>,

    params: AudioFetchParams,
}

// Might be replaced by enum from std once stable
#[derive(PartialEq, Eq)]
enum ControlFlow {
    Break,
    Continue,
}

impl AudioFileFetch {
    fn has_download_slots_available(&self) -> bool {
        self.shared.download_slots.available_permits() > 0
    }

    fn download_range(&mut self, offset: usize, mut length: usize) -> AudioFileResult {
        self.shared.cancellation.check()?;
        if length < self.params.minimum_download_size {
            length = self.params.minimum_download_size;
        }

        // If we are in streaming mode (so not seeking) then start downloading as large
        // of chunks as possible for better throughput and improved CPU usage, while
        // still being reasonably responsive (~1 second) in case we want to seek.
        if self.shared.is_download_streaming() {
            let throughput = self.shared.throughput();
            length = max(length, throughput);
        }

        if offset >= self.shared.file_size {
            return Ok(());
        }
        length = min(length, self.shared.file_size - offset);
        let mut ranges_to_request = RangeSet::new();
        ranges_to_request.add_range(&Range::new(offset, length));

        // The iteration that follows spawns streamers fast, without awaiting them,
        // so holding the lock for the entire scope of this function should be faster
        // then locking and unlocking multiple times.
        let mut download_status = self
            .shared
            .download_status
            .lock()
            .expect(DOWNLOAD_STATUS_POISON_MSG);

        ranges_to_request.subtract_range_set(&download_status.downloaded);
        ranges_to_request.subtract_range_set(&download_status.requested);

        // TODO : refresh cdn_url when the token expired

        for range in ranges_to_request.iter() {
            download_status.requested.add_range(range);

            let streaming_request = StreamingRequest {
                initial_response: None,
                offset: range.start,
                length: range.length,
            };

            self.session.spawn(receive_data(
                self.session.clone(),
                self.shared.clone(),
                self.file_data_tx.clone(),
                streaming_request,
            ));
        }

        Ok(())
    }

    fn pre_fetch_more_data(&mut self, bytes: usize) -> AudioFileResult {
        // determine what is still missing
        let mut missing_data = RangeSet::new();
        missing_data.add_range(&Range::new(0, self.shared.file_size));
        {
            let download_status = self
                .shared
                .download_status
                .lock()
                .expect(DOWNLOAD_STATUS_POISON_MSG);
            missing_data.subtract_range_set(&download_status.downloaded);
            missing_data.subtract_range_set(&download_status.requested);
        }

        // download data from after the current read position first
        let mut tail_end = RangeSet::new();
        let read_position = self.shared.read_position();
        tail_end.add_range(&Range::new(
            read_position,
            self.shared.file_size - read_position,
        ));
        let tail_end = tail_end.intersection(&missing_data);

        if !tail_end.is_empty() {
            let range = tail_end.get_range(0);
            let offset = range.start;
            let length = min(range.length, bytes);
            self.download_range(offset, length)?;
        } else if !missing_data.is_empty() {
            // ok, the tail is downloaded, download something fom the beginning.
            let range = missing_data.get_range(0);
            let offset = range.start;
            let length = min(range.length, bytes);
            self.download_range(offset, length)?;
        }

        Ok(())
    }

    fn handle_file_data(&mut self, data: ReceivedData) -> Result<ControlFlow, Error> {
        self.shared.cancellation.check()?;
        match data {
            ReceivedData::Throughput(mut throughput) => {
                if throughput < self.params.minimum_throughput {
                    warn!(
                        "Throughput {} kbps lower than minimum {}, setting to minimum",
                        throughput / 1000,
                        self.params.minimum_throughput / 1000,
                    );
                    throughput = self.params.minimum_throughput;
                }

                let old_throughput = self.shared.throughput();
                let avg_throughput = if old_throughput > 0 {
                    old_throughput.midpoint(throughput)
                } else {
                    throughput
                };

                // print when the new estimate deviates by more than 10% from the last
                if f32::abs((avg_throughput as f32 - old_throughput as f32) / old_throughput as f32)
                    > 0.1
                {
                    trace!(
                        "Throughput now estimated as: {} kbps",
                        avg_throughput / 1000
                    );
                }

                self.shared.set_throughput(avg_throughput);
            }
            ReceivedData::ResponseTime(mut response_time) => {
                if response_time > self.params.maximum_assumed_ping_time {
                    warn!(
                        "Time to first byte {} ms exceeds maximum {}, setting to maximum",
                        response_time.as_millis(),
                        self.params.maximum_assumed_ping_time.as_millis()
                    );
                    response_time = self.params.maximum_assumed_ping_time;
                }

                let old_ping_time_ms = self.shared.ping_time().as_millis();

                // prune old response times. Keep at most two so we can push a third.
                while self.network_response_times.len() >= 3 {
                    self.network_response_times.remove(0);
                }

                // record the response time
                self.network_response_times.push(response_time);

                // stats::median is experimental. So we calculate the median of up to three ourselves.
                let ping_time = {
                    match self.network_response_times.len() {
                        1 => self.network_response_times[0],
                        2 => (self.network_response_times[0] + self.network_response_times[1]) / 2,
                        3 => {
                            let mut times = self.network_response_times.clone();
                            times.sort_unstable();
                            times[1]
                        }
                        _ => unreachable!(),
                    }
                };

                // print when the new estimate deviates by more than 10% from the last
                if f32::abs(
                    (ping_time.as_millis() as f32 - old_ping_time_ms as f32)
                        / old_ping_time_ms as f32,
                ) > 0.1
                {
                    trace!(
                        "Time to first byte now estimated as: {} ms",
                        ping_time.as_millis()
                    );
                }

                // store our new estimate for everyone to see
                self.shared.set_ping_time(ping_time);
            }
            ReceivedData::Data(data) => {
                match self.output.as_mut() {
                    Some(output) => {
                        output.write_chunk(data.offset as u64, &data.data)?;
                    }
                    None => return Err(AudioFileError::Output.into()),
                }

                let received_range = Range::new(data.offset, data.data.len());

                let full = {
                    let mut download_status = self
                        .shared
                        .download_status
                        .lock()
                        .expect(DOWNLOAD_STATUS_POISON_MSG);
                    download_status.downloaded.add_range(&received_range);
                    self.shared.cond.notify_all();

                    download_status.downloaded.contained_length_from_value(0)
                        >= self.shared.file_size
                };

                if full {
                    self.finish()?;
                    return Ok(ControlFlow::Break);
                }
            }
        }

        Ok(ControlFlow::Continue)
    }

    fn handle_stream_loader_command(
        &mut self,
        cmd: StreamLoaderCommand,
    ) -> Result<ControlFlow, Error> {
        match cmd {
            StreamLoaderCommand::Fetch(request) => {
                self.download_range(request.start, request.length)?
            }
            StreamLoaderCommand::Close => return Ok(ControlFlow::Break),
        }

        Ok(ControlFlow::Continue)
    }

    fn finish(&mut self) -> AudioFileResult {
        let output = self.output.take();

        let complete_tx = self.complete_tx.take();

        if let Some(mut output) = output {
            output.rewind()?;
            if let Some(complete_tx) = complete_tx {
                complete_tx
                    .send(output)
                    .map_err(|_| AudioFileError::Channel)?;
            }
        }

        Ok(())
    }
}

pub(super) async fn audio_file_fetch(
    session: Session,
    shared: Arc<AudioFileShared>,
    initial_request: StreamingRequest,
    output: ScratchFile,
    mut stream_loader_command_rx: mpsc::UnboundedReceiver<StreamLoaderCommand>,
    complete_tx: oneshot::Sender<ScratchFile>,
) -> AudioFileResult {
    let (file_data_tx, mut file_data_rx) = mpsc::channel(AUDIO_DATA_QUEUE_CAPACITY);

    {
        let requested_range = Range::new(initial_request.offset, initial_request.length);

        let mut download_status = shared
            .download_status
            .lock()
            .expect(DOWNLOAD_STATUS_POISON_MSG);
        download_status.requested.add_range(&requested_range);
    }

    session.spawn(receive_data(
        session.clone(),
        shared.clone(),
        file_data_tx.clone(),
        initial_request,
    ));

    let params = AudioFetchParams::get();

    let mut fetch = AudioFileFetch {
        session: session.clone(),
        shared,
        output: Some(output),

        file_data_tx,
        complete_tx: Some(complete_tx),
        network_response_times: Vec::with_capacity(3),

        params: params.clone(),
    };

    loop {
        tokio::select! {
            biased;
            _ = fetch.shared.cancellation.cancelled() => break,
            cmd = stream_loader_command_rx.recv() => {
                match cmd {
                        Some(cmd) => {
                            if fetch.handle_stream_loader_command(cmd)? == ControlFlow::Break {
                                break;
                            }
                        }
                        None => break,
                    }
                }
            data = file_data_rx.recv() => {
                match data {
                    Some(data) => {
                        if fetch.handle_file_data(data)? == ControlFlow::Break {
                            break;
                        }
                    }
                    None => break,
                }
            },
            else => (),
        }

        if fetch.shared.is_download_streaming() && fetch.has_download_slots_available() {
            let bytes_pending: usize = {
                let download_status = fetch
                    .shared
                    .download_status
                    .lock()
                    .expect(DOWNLOAD_STATUS_POISON_MSG);

                download_status.pending_bytes()
            };

            let ping_time_seconds = fetch.shared.ping_time().as_secs_f32();
            let throughput = fetch.shared.throughput();

            let desired_pending_bytes = max(
                (params.prefetch_threshold_factor
                    * ping_time_seconds
                    * fetch.shared.bytes_per_second as f32) as usize,
                (ping_time_seconds * throughput as f32) as usize,
            );

            if bytes_pending < desired_pending_bytes {
                fetch.pre_fetch_more_data(desired_pending_bytes - bytes_pending)?;
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn accept_range(server: &tokio::net::TcpListener) -> (tokio::net::TcpStream, String) {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let (mut socket, _) = server.accept().await.unwrap();
        let mut lines = BufReader::new(&mut socket).lines();
        let mut range = None;
        while let Some(line) = lines.next_line().await.unwrap() {
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("range") {
                    range = Some(value.trim().to_owned());
                }
            }
        }
        (socket, range.unwrap())
    }

    async fn send(server: &tokio::net::TcpListener, range_header: &str, response: &[u8]) -> tokio::net::TcpStream {
        use tokio::io::AsyncWriteExt;
        let (mut socket, range) = accept_range(server).await;
        assert_eq!(range, range_header);
        socket.write_all(response).await.unwrap();
        socket
    }

    async fn reply(server: &tokio::net::TcpListener, range_header: &str, response: &[u8]) {
        use tokio::io::AsyncWriteExt;
        send(server, range_header, response).await.shutdown().await.unwrap();
    }

    const CUT: &[u8] = b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-7/8\r\nContent-Length: 8\r\nConnection: close\r\n\r\nabc";

    #[tokio::test]
    async fn interrupted_audio_first_range_covers_playback_while_next_request_stalls() {
        use std::io::Read;
        use tokio::io::AsyncWriteExt;
        const RATE: usize = 320 * 1024 / 8;
        const SIZE: usize = 512 * 1024;
        const HEADER: usize = 8192;
        let phase = std::cell::Cell::new("open");
        let ready = std::cell::Cell::new(0);
        let requested = AudioFetchParams::get().initial_size(RATE);
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/fixture", server.local_addr().unwrap());
        let (seen, consumed) = oneshot::channel();
        let serve = async {
            let end = requested - 1;
            let mut response = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{end}/{SIZE}\r\nContent-Length: {requested}\r\nConnection: close\r\n\r\n"
            ).into_bytes();
            response.extend_from_slice(&[0x5a; HEADER]);
            let mut socket = send(&server, &format!("bytes=0-{end}"), &response).await;
            // Data must be usable before the whole range arrives. No subsequent
            // GET gets a response during this playback window.
            consumed.await.unwrap();
            socket.write_all(&vec![0x5a; requested - HEADER]).await.unwrap();
            socket.shutdown().await.unwrap();
        };
        let run = async {
            let session = Session::new(Default::default(), None);
            let (tx, complete) = oneshot::channel();
            let mut reader = super::super::AudioFileStreaming::open_urls(
                session, &[&url], tx, RATE, super::super::LoadCancellation::new(),
            ).await.unwrap();
            assert_eq!(reader.shared.file_size, SIZE);
            phase.set("first bytes");
            while reader.shared.coverage().1 < HEADER { tokio::task::yield_now().await; }
            let mut prefix = [0u8; HEADER];
            reader.read_exact(&mut prefix).unwrap();
            assert!(prefix.iter().all(|&byte| byte == 0x5a));
            reader.shared.set_download_streaming(true);
            seen.send(()).unwrap();
            phase.set("rest of first response");
            while reader.shared.coverage().1 < requested - HEADER {
                ready.set(reader.shared.coverage().1);
                tokio::task::yield_now().await;
            }
            phase.set("second request");
            let (_, available, _) = reader.shared.coverage();
            assert!(available >= RATE * 5, "only {available} bytes ahead of the decoder");
            let mut window = vec![0; RATE * 5];
            reader.read_exact(&mut window[..RATE]).unwrap();
            // Verify that the next GET really is in flight. Hold its socket
            // open without responding while the next four seconds are read.
            let (_held, range) = accept_range(&server).await;
            assert!(range.starts_with(&format!("bytes={requested}-")));
            reader.read_exact(&mut window[RATE..]).unwrap();
            assert!(window.iter().all(|&byte| byte == 0x5a));
            reader.shared.cancellation.cancel();
            // Wait for the fetch loop to drop its completion sender and the
            // pending transfer to release the only slot before closing the
            // server socket. Runtime teardown must not do the cleanup for us.
            phase.set("fetch cleanup");
            assert!(complete.await.is_err());
            let _slot = reader.shared.download_slots.acquire().await.unwrap();
        };
        if tokio::time::timeout(Duration::from_secs(6), async { tokio::join!(serve, run) }).await.is_err() {
            panic!("timed out in {} with {} bytes ready", phase.get(), ready.get());
        }
    }

    #[tokio::test]
    async fn interrupted_audio_valid_headers_without_data_do_not_win() {
        use std::io::Read;
        let stuck = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let good = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stalled = format!("http://{}/stuck", stuck.local_addr().unwrap());
        let healthy = format!("http://{}/good", good.local_addr().unwrap());
        let serve = async {
            let _hold = send(&stuck, "bytes=0-7", &CUT[..CUT.len()-3]).await;
            reply(&good, "bytes=0-7", b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-7/8\r\nContent-Length: 8\r\n\r\nabcdefgh").await;
        };
        let run = async {
            let session = Session::new(Default::default(), None);
            let (mut reader, writer, rx) = super::super::tests::stream_from(8, healthy.clone());
            let (request, url, file_size) = super::super::select_initial(
                &session, &reader.shared.cancellation, &[&stalled, &healthy], 8,
            ).await.unwrap();
            assert_eq!(url, healthy);
            assert_eq!(file_size, 8);
            let (tx, complete) = oneshot::channel();
            audio_file_fetch(session, reader.shared.clone(), request, writer, rx, tx).await.unwrap();
            let mut bytes = [0; 8];
            complete.await.unwrap().read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, b"abcdefgh");
            bytes.fill(0);
            reader.read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, b"abcdefgh");
        };
        tokio::time::timeout(Duration::from_secs(6), async { tokio::join!(serve, run) }).await.unwrap();
    }

    #[tokio::test]
    async fn interrupted_audio_cancel_before_first_byte_drops_the_pending_response() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/slow", server.local_addr().unwrap());
        let session = Session::new(Default::default(), None);
        let cancel = super::super::LoadCancellation::new();
        let respond = async {
            let _hold = send(&server, "bytes=0-7", &CUT[..CUT.len()-3]).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel.cancel();
        };
        let run = async {
            let mut calls = 0;
            let outcome = super::super::first_cdn_response(&[url.as_str(), "unused"], |edge| {
                calls += 1;
                super::super::initial_stream(&session, &cancel, edge, 8, true)
            }).await;
            assert!(matches!(outcome, Err(e) if e.kind == ErrorKind::Aborted));
            assert_eq!(calls, 1);
        };
        tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(respond, run) }).await.unwrap();
    }

    #[tokio::test]
    async fn interrupted_audio_only_edge_disconnects_before_its_first_byte() {
        resume_cut(false, &CUT[..CUT.len() - 3], "bytes=0-7",
            b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-7/8\r\nContent-Length: 8\r\n\r\nabcdefgh").await;
    }

    #[tokio::test]
    async fn interrupted_audio_resumes_at_the_first_unreceived_byte() {
        resume_cut(true, CUT, "bytes=3-7",
            b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nContent-Length: 5\r\n\r\ndefgh").await;
    }

    async fn resume_cut(competing: bool, first: &[u8], suffix: &str, second: &[u8]) {
        use std::io::Read;
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/fixture", server.local_addr().unwrap());
        let respond = async {
            reply(&server, "bytes=0-7", first).await;
            reply(&server, suffix, second).await;
        };
        let run = async {
            let session = Session::new(Default::default(), None);
            let (mut reader, writer, rx) = super::super::tests::stream_from(8, url.clone());
            let (tx, complete) = oneshot::channel();
            let choices = if competing {
                vec![url.as_str(), "unused"]
            } else {
                vec![url.as_str()]
            };
            let (request, _, _) = super::super::select_initial(
                &session, &reader.shared.cancellation, &choices, 8,
            ).await.unwrap();
            audio_file_fetch(session, reader.shared.clone(), request, writer, rx, tx)
                .await
                .unwrap();
            let mut bytes = [0; 8];
            complete.await.unwrap().read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, b"abcdefgh");
            bytes.fill(0);
            reader.read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, b"abcdefgh");
        };
        tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(respond, run) })
            .await
            .unwrap();
    }

    #[test]
    fn large_ranges_do_not_wrap_the_rate_on_mips() {
        let mib = 1024 * 1024;
        assert_eq!(bytes_per_second(8 * mib, 2000), 4 * mib);
        assert_eq!(
            bytes_per_second(32 * mib, 1),
            usize::try_from(32_000u64 * 1024 * 1024).unwrap_or(usize::MAX)
        );
        assert_eq!(bytes_per_second(1023, 300), 3410);
        assert_eq!(bytes_per_second(4096, usize::MAX as u128 + 1), 0);
    }

    #[tokio::test]
    async fn interrupted_audio_releases_only_the_missing_suffix_and_stops_after_one_retry() {
        const SHORT: &[u8] = b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nContent-Length: 2\r\n\r\nde";
        const WRONG_SIZE: &[u8] = b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/9\r\nContent-Length: 5\r\n\r\ndefgh";
        const REFUSED: &[u8] = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n";
        for (first, retry, expected, kind) in [
            (CUT, Some(SHORT), "abcde", ErrorKind::Unavailable),
            (CUT, Some(WRONG_SIZE), "abc", ErrorKind::DataLoss),
            (REFUSED, None, "", ErrorKind::FailedPrecondition),
        ] {
            let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/fixture", server.local_addr().unwrap());
            let session = Session::new(Default::default(), None);
            let (reader, _writer, _rx) = super::super::tests::stream_from(8, url.clone());
            let shared = reader.shared;
            shared
                .download_status
                .lock()
                .unwrap()
                .requested
                .add_range(&Range::new(0, 8));
            let (tx, mut rx) = mpsc::channel(12);
            let serve = async {
                reply(&server, "bytes=0-7", first).await;
                if let Some(data) = retry {
                    reply(&server, "bytes=3-7", data).await;
                }
            };
            let request = StreamingRequest {
                initial_response: None,
                offset: 0,
                length: 8,
            };
            let task = receive_data(session.clone(), shared.clone(), tx, request);
            let (_, result) =
                tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(serve, task) })
                    .await
                    .unwrap();
            assert_eq!(result.unwrap_err().kind, kind);
            assert_eq!(shared.download_slots.available_permits(), 1);
            let mut bytes = Vec::new();
            while let Some(data) = rx.recv().await {
                if let ReceivedData::Data(chunk) = data {
                    assert_eq!(chunk.offset, bytes.len());
                    bytes.extend_from_slice(&chunk.data);
                }
            }
            assert_eq!(bytes, expected.as_bytes());
            let status = shared.download_status.lock().unwrap();
            assert_eq!(
                status.requested.contained_length_from_value(0),
                expected.len()
            );
            assert_eq!(status.pending_bytes(), expected.len());
        }
    }

    #[tokio::test]
    async fn interrupted_audio_allows_a_queued_seek_after_a_short_cooldown() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/fixture", server.local_addr().unwrap());
        let session = Session::new(Default::default(), None);
        let (reader, _writer, _rx) = super::super::tests::stream_from(8, url.clone());
        let shared = reader.shared;
        shared
            .download_status
            .lock()
            .unwrap()
            .requested
            .add_range(&Range::new(0, 8));
        let (tx, mut rx) = mpsc::channel(8);
        let work = |offset, length| {
            receive_data(
                session.clone(),
                shared.clone(),
                tx.clone(),
                StreamingRequest {
                    initial_response: None,
                    offset,
                    length,
                },
            )
        };
        let serve = async {
            reply(
                &server,
                "bytes=0-2",
                b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\n\r\n",
            )
            .await;
            let start = Instant::now();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(shared.download_slots.available_permits(), 0);
            let probe = session.spclient().stream_from_cdn(url.as_str(), 3, 5);
            assert!(matches!(probe, Err(error) if error.kind == ErrorKind::ResourceExhausted));
            reply(&server, "bytes=3-7", b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nContent-Length: 5\r\n\r\ndefgh").await;
            assert!(start.elapsed() >= Duration::from_millis(950));
        };
        let (first, seek, _) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(biased; work(0, 3), work(3, 5), serve)
        })
        .await
        .unwrap();
        assert_eq!(first.unwrap_err().kind, ErrorKind::FailedPrecondition);
        seek.unwrap();
        drop(tx);
        let mut bytes = Vec::new();
        while let Some(data) = rx.recv().await {
            if let ReceivedData::Data(chunk) = data {
                assert_eq!(chunk.offset, 3 + bytes.len());
                bytes.extend_from_slice(&chunk.data);
            }
        }
        assert_eq!(bytes, b"defgh");
    }

    #[tokio::test]
    async fn interrupted_audio_cancellation_releases_the_slot_during_retry() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/fixture", server.local_addr().unwrap());
        let (reader, _writer, _rx) = super::super::tests::stream_from(8, url);
        let shared = reader.shared;
        shared
            .download_status
            .lock()
            .unwrap()
            .requested
            .add_range(&Range::new(0, 8));
        let (tx, _data) = mpsc::channel(AUDIO_DATA_QUEUE_CAPACITY);
        let serve = async {
            reply(&server, "bytes=0-7", CUT).await;
            let (socket, _) = server.accept().await.unwrap();
            assert_eq!(shared.download_slots.available_permits(), 0);
            shared.cancellation.cancel();
            socket
        };
        let request = StreamingRequest {
            initial_response: None,
            offset: 0,
            length: 8,
        };
        let task = receive_data(
            Session::new(Default::default(), None),
            shared.clone(),
            tx,
            request,
        );
        let (_open_socket, result) =
            tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(serve, task) })
                .await
                .unwrap();
        assert_eq!(result.unwrap_err().kind, ErrorKind::Aborted);
        assert_eq!(shared.download_slots.available_permits(), 1);
        assert_eq!(shared.download_status.lock().unwrap().pending_bytes(), 3);
    }

    #[tokio::test]
    async fn only_successful_writes_publish_and_complete_the_track() {
        use std::io::Read;
        let (mut reader, writer, _commands) = super::super::tests::stream(8);
        let (complete_tx, complete_rx) = oneshot::channel();
        let (file_data_tx, _rx) = mpsc::channel(AUDIO_DATA_QUEUE_CAPACITY);
        let mut fetch = AudioFileFetch {
            session: Session::new(Default::default(), None),
            shared: reader.shared.clone(),
            output: Some(writer),
            file_data_tx,
            complete_tx: Some(complete_tx),
            network_response_times: Vec::new(),
            params: AudioFetchParams::default(),
        };
        fetch
            .shared
            .download_status
            .lock()
            .unwrap()
            .requested
            .add_range(&Range::new(0, 8));
        // Even a saturated estimate must fit in the remaining file. The
        // entire range is already requested, so this sends no network I/O.
        fetch.shared.set_download_streaming(true);
        for _ in 0..2 {
            fetch
                .handle_file_data(ReceivedData::Throughput(usize::MAX))
                .unwrap();
        }
        assert_eq!(fetch.shared.throughput(), usize::MAX);
        fetch.download_range(4, 1).unwrap();
        let chunk = |offset, data| {
            ReceivedData::Data(PartialFileData {
                offset,
                data: Bytes::from_static(data),
            })
        };
        assert!(fetch.handle_file_data(chunk(7, b"XX")).is_err());
        assert_eq!(
            fetch.shared.download_status.lock().unwrap().pending_bytes(),
            8
        );
        assert!(fetch.handle_file_data(chunk(4, b"5678")).unwrap() == ControlFlow::Continue);
        assert_eq!(
            fetch.shared.download_status.lock().unwrap().pending_bytes(),
            4
        );
        assert!(fetch.handle_file_data(chunk(0, b"1234")).unwrap() == ControlFlow::Break);
        let mut bytes = [0; 8];
        complete_rx.await.unwrap().read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"12345678");
        bytes.fill(0);
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"12345678");
    }

    #[test]
    fn pending_includes_queued_data_but_excludes_failed_suffixes() {
        let mut status = super::super::AudioFileDownloadStatus {
            requested: RangeSet::new(),
            downloaded: RangeSet::new(),
        };
        for i in (0..128).step_by(2).chain((1..128).step_by(2)) {
            let start = i * 64;
            status.requested.add_range(&Range::new(start, 64));
            status.downloaded.add_range(&Range::new(start, 16));
            status.requested.subtract_range(&Range::new(start + 48, 16));
            assert_eq!(
                status.pending_bytes(),
                status.requested.minus(&status.downloaded).len()
            );
        }
        assert_eq!(status.pending_bytes(), 128 * 32);
        for i in (0..128).rev() {
            let start = i * 64;
            status.requested.add_range(&Range::new(start + 48, 16));
            status.downloaded.add_range(&Range::new(start + 16, 48));
            assert_eq!(status.pending_bytes(), i * 32);
        }
    }
}
