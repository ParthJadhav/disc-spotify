use super::*;
use std::{io::Write, thread, time::Instant};

#[tokio::test]
async fn resolved_cache_hit_keeps_the_file_and_respects_cancellation() {
    let directory = tempfile::tempdir().unwrap();
    let id = FileId([4; 20]);
    let cache = librespot_core::cache::Cache::new(None, None, Some(directory.path()), None).unwrap();
    let path = cache.save_file(id, &mut &b"test"[..]).unwrap();
    let session = Session::new(Default::default(), Some(cache));
    let resolved = AudioFile::resolve(&session, id).await.unwrap();
    assert_eq!(resolved.file_id(), id);
    let cancelled = AudioFile::resolve(&session, id).await.unwrap();
    fs::remove_file(path).unwrap();
    let token = LoadCancellation::new();
    let mut file = resolved.open(1024, token.clone()).await.unwrap();
    assert!(file.is_cached());
    let mut bytes = [0; 4];
    file.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"test");
    token.cancel();
    assert!(file.get_stream_loader_controller().is_err());
    assert!(cancelled.open(1024, token).await.is_err());
}

pub(super) fn stream(
    size: usize,
) -> (
    AudioFileStreaming,
    ScratchFile,
    mpsc::UnboundedReceiver<StreamLoaderCommand>,
) {
    stream_from(size, String::new())
}

pub(super) fn stream_from(
    size: usize,
    cdn_url: String,
) -> (
    AudioFileStreaming,
    ScratchFile,
    mpsc::UnboundedReceiver<StreamLoaderCommand>,
) {
    stream_at_rate(size, cdn_url, 1)
}

pub(super) fn stream_at_rate(
    size: usize,
    cdn_url: String,
    bytes_per_second: usize,
) -> (
    AudioFileStreaming,
    ScratchFile,
    mpsc::UnboundedReceiver<StreamLoaderCommand>,
) {
    let directory = tempfile::tempdir().unwrap();
    let (writer, read_file) = create_audio_spool(size as u64, directory.path()).unwrap();
    let cancellation = LoadCancellation::new();
    let shared = Arc::new(AudioFileShared {
        cancellation: cancellation.clone(),
        cdn_url,
        file_size: size,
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
    cancellation.register(&shared);
    let (stream_loader_command_tx, rx) = mpsc::unbounded_channel();
    (
        AudioFileStreaming {
            wait_reports: 0,
            read_file,
            position: 0,
            stream_loader_command_tx,
            shared,
        },
        writer,
        rx,
    )
}

#[test]
fn end_relative_seeks_follow_the_spool_and_reject_overflow() {
    let (mut file, mut writer, mut commands) = stream(16);
    writer.write_all(b"0123456789abcdef").unwrap();
    file.shared
        .download_status
        .lock()
        .unwrap()
        .downloaded
        .add_range(&Range::new(0, 16));
    file.seek(SeekFrom::Start(15)).unwrap();
    assert_eq!(file.seek(SeekFrom::End(0)).unwrap(), 16);
    assert_eq!(file.read(&mut [0]).unwrap(), 0);
    assert_eq!(file.seek(SeekFrom::End(-1)).unwrap(), 15);
    assert_eq!(file.seek(SeekFrom::Current(-2)).unwrap(), 13);
    for offset in [
        SeekFrom::End(2),
        SeekFrom::Current(i64::MAX),
        SeekFrom::End(i64::MIN),
        SeekFrom::Start(u64::MAX),
    ] {
        assert_eq!(
            file.seek(offset).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(file.shared.read_position(), 13);
    }
    let mut bytes = [0; 3];
    file.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"def");
    assert!(commands.try_recv().is_err());
}

#[test]
fn unrelated_downloads_cannot_keep_a_missing_byte_waiting_forever() {
    let (mut file, _writer, mut commands) = stream(4096);
    let shared = file.shared.clone();
    let start = Instant::now();
    let waiter = thread::spawn(move || file.read(&mut [0]));
    assert!(matches!(
        commands.blocking_recv(),
        Some(StreamLoaderCommand::Fetch(_))
    ));
    // Mimic another range progressing well past the missing byte's stall budget.
    let limit = Instant::now() + AudioFetchParams::get().download_timeout + Duration::from_secs(3);
    let mut offset = 1024;
    while !waiter.is_finished() && Instant::now() < limit {
        thread::sleep(Duration::from_millis(50));
        let mut status = shared.download_status.lock().unwrap();
        status.downloaded.add_range(&Range::new(offset, 1));
        offset += 1;
        shared.cond.notify_all();
    }
    shared.cancellation.cancel();
    assert_eq!(
        waiter.join().unwrap().unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert!(start.elapsed() >= AudioFetchParams::get().download_timeout);
    assert_eq!(shared.cancellation.read_progress(), 0);
}

#[test]
fn partial_reads_preserve_gaps_and_ignore_the_writers_cursor() {
    let (mut file, mut writer, mut commands) = stream(16);
    let shared = file.shared.clone();
    writer.write_all(b"0123456789abcdef").unwrap();
    {
        let mut status = shared.download_status.lock().unwrap();
        status.downloaded.add_range(&Range::new(0, 5));
        status.downloaded.add_range(&Range::new(12, 4));
        status.requested.add_range(&Range::new(7, 2));
    }
    let mut data = [0; 16];
    file.read_exact(&mut data[..2]).unwrap();
    assert!(commands.try_recv().is_err());
    writer.seek(SeekFrom::Start(9)).unwrap();
    assert_eq!(file.read(&mut data[2..]).unwrap(), 3);
    for (start, length) in [(5, 2), (9, 3)] {
        let StreamLoaderCommand::Fetch(range) = commands.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!((range.start, range.length), (start, length));
    }
    assert!(commands.try_recv().is_err());
    shared
        .download_status
        .lock()
        .unwrap()
        .downloaded
        .add_range(&Range::new(5, 7));
    file.read_exact(&mut data[5..]).unwrap();
    assert_eq!(&data, b"0123456789abcdef");
    assert_eq!(shared.cancellation.read_progress(), 16);
    assert_eq!(shared.read_position(), 16);
    file.rewind().unwrap();
    shared.cancellation.cancel();
    assert_eq!(
        file.read(&mut data).unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
}

#[test]
fn first_request_scales_with_nominal_rate_but_caps_speculation() {
    let params = AudioFetchParams::default();
    assert_eq!(params.initial_size(0), 64 * 1024);
    for kbps in [96, 160, 320] {
        let rate = kbps * 1024 / 8;
        assert_eq!(params.initial_size(rate), 6 * rate);
    }
    assert_eq!(params.initial_size(usize::MAX), 256 * 1024);
    let short = AudioFetchParams { read_ahead_during_playback: Duration::ZERO, ..params };
    assert_eq!(short.initial_size(40 * 1024), 64 * 1024);
}

#[test]
fn streaming_headroom_stops_at_the_first_missing_byte() {
    let (file, _writer, _commands) = stream(32);
    let shared = &file.shared;
    {
        let mut status = shared.download_status.lock().unwrap();
        status.requested.add_range(&Range::new(0, 24));
        status.downloaded.add_range(&Range::new(0, 9));
        status.downloaded.add_range(&Range::new(12, 10));
    }
    shared.set_read_position(7);
    assert_eq!(shared.coverage(), (7, 2, 17));
    shared.set_read_position(10);
    assert_eq!(shared.coverage(), (10, 0, 14));
    shared.set_read_position(32);
    assert_eq!(shared.coverage(), (32, 0, 0));
}

#[test]
fn slow_read_diagnostics_are_numeric_and_bounded_per_stream() {
    let mut remaining = 1;
    assert!(wait_report(&mut remaining, Duration::from_millis(19), 1, 99, false).is_none());
    let line = wait_report(&mut remaining, Duration::from_micros(44_921), 65536, 4087, true).unwrap();
    assert_eq!(line, r#"{"event":"disc_audio_wait_v1","streaming":true,"offset":65536,"ready":4087,"wait_us":44921}"#);
    assert!(wait_report(&mut remaining, Duration::from_secs(1), 3, 4, true).is_none());
}

#[test]
fn a_waiting_reader_only_consumes_published_bytes_and_prefetches_once() {
    let (mut file, mut writer, mut commands) = stream(16);
    let shared = file.shared.clone();
    shared.set_download_streaming(true);
    let waiter = thread::spawn(move || {
        let mut buf = [0; 4];
        let n = file.read(&mut buf).unwrap();
        (file, n, buf)
    });
    let Some(StreamLoaderCommand::Fetch(range)) = commands.blocking_recv() else {
        panic!("missing read-ahead request")
    };
    // Four bytes plus five seconds of read-ahead at one byte per second.
    assert_eq!((range.start, range.length), (0, 9));
    writer.write_all(b"abcdefghi").unwrap();
    {
        let mut status = shared.download_status.lock().unwrap();
        status.requested.add_range(&range);
        status.downloaded.add_range(&Range::new(0, 2));
        shared.cond.notify_all();
    }
    let (mut file, n, buf) = waiter.join().unwrap();
    assert_eq!(n, 2);
    assert_eq!(&buf, b"ab\0\0");
    shared
        .download_status
        .lock()
        .unwrap()
        .downloaded
        .add_range(&Range::new(2, 2));
    let mut next = [0; 2];
    file.read_exact(&mut next).unwrap();
    assert_eq!(&next, b"cd");
    assert_eq!(shared.read_position(), 4);
    assert!(commands.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn slow_first_edge_only_starts_one_delayed_alternative() {
    use std::cell::RefCell;
    use tokio::time::{Instant, sleep};
    let start = Instant::now();
    let calls = RefCell::new(Vec::new());
    let grace = AudioFetchParams::get().maximum_assumed_ping_time;
    let winner = first_cdn_response(&["slow", "fast", "unused"], |name| {
        calls.borrow_mut().push((name, start.elapsed()));
        async move {
            sleep(if name == "slow" { Duration::from_secs(6) } else { Duration::from_millis(50) }).await;
            Ok(Some(name))
        }
    }).await.unwrap();
    assert_eq!(winner, "fast");
    assert_eq!(start.elapsed(), grace + Duration::from_millis(50));
    assert_eq!(calls.into_inner(), [("slow", Duration::ZERO), ("fast", grace)]);
}

#[tokio::test(start_paused = true)]
async fn fast_responses_and_immediate_failures_do_not_wait_for_the_timer() {
    let start = tokio::time::Instant::now();
    let mut calls = Vec::new();
    let winner = first_cdn_response(&["bad", "good", "unused"], |name| {
        calls.push(name);
        std::future::ready(Ok((name != "bad").then_some(name)))
    }).await.unwrap();
    assert_eq!(winner, "good");
    assert_eq!(start.elapsed(), Duration::ZERO);
    assert_eq!(calls, ["bad", "good"]);
}

#[tokio::test(start_paused = true)]
async fn invalid_alternative_does_not_cancel_a_slow_valid_primary() {
    let mut calls = Vec::new();
    let winner = first_cdn_response(&["slow", "invalid", "unused"], |name| {
        calls.push(name);
        async move {
            if name == "slow" {
                tokio::time::sleep(Duration::from_secs(2)).await;
                Ok(Some(name))
            } else {
                Ok(None)
            }
        }
    }).await.unwrap();
    assert_eq!(winner, "slow");
    assert_eq!(calls, ["slow", "invalid"]);
}

#[tokio::test(start_paused = true)]
async fn throttled_alternative_does_not_discard_authorized_work_or_probe_a_third_host() {
    for success in [true, false] {
        let mut calls = Vec::new();
        let result = first_cdn_response(&["slow", "cooldown", "unused"], |name| {
            calls.push(name);
            async move {
                if name == "slow" {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    Ok(success.then_some(name))
                } else {
                    Err(Error::resource_exhausted("cooldown"))
                }
            }
        }).await;
        assert_eq!(calls, ["slow", "cooldown"]);
        if success {
            assert_eq!(result.unwrap(), "slow");
        } else {
            assert_eq!(result.unwrap_err().kind, librespot_core::error::ErrorKind::ResourceExhausted);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn cancelling_selection_drops_both_requests() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Guard<'a>(&'a AtomicUsize);
    impl Drop for Guard<'_> {
        fn drop(&mut self) { self.0.fetch_add(1, Ordering::Relaxed); }
    }
    let drops = AtomicUsize::new(0);
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        first_cdn_response(&["a", "b", "c"], |_| async {
            let _guard = Guard(&drops);
            std::future::pending::<Result<Option<()>, Error>>().await
        }),
    ).await;
    assert!(result.is_err());
    assert_eq!(drops.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn initial_range_obeys_a_throttled_hosts_retry_after() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/fixture", server.local_addr().unwrap());
    let respond = async {
        let (mut socket, _) = server.accept().await.unwrap();
        let mut lines = BufReader::new(&mut socket).lines();
        let mut range = false;
        while let Some(line) = lines.next_line().await.unwrap() {
            if line.is_empty() { break; }
            range |= line.eq_ignore_ascii_case("Range: bytes=0-9");
        }
        assert!(range);
        socket.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 15\r\nContent-Length: 0\r\n\r\n")
            .await.unwrap();
    };
    let session = Session::new(Default::default(), None);
    let cancel = LoadCancellation::new();
    let run = async {
        let mut calls = 0;
        let result = first_cdn_response(&[url.as_str(), "unused"], |name| {
            calls += 1;
            initial_stream(&session, &cancel, name, 10, true)
        }).await;
        assert_eq!(calls, 1);
        assert!(matches!(result, Err(error) if error.kind == librespot_core::error::ErrorKind::ResourceExhausted));
        let retry = session.spclient().stream_from_cdn(url.as_str(), 0, 10);
        assert!(matches!(retry, Err(error) if error.kind == librespot_core::error::ErrorKind::ResourceExhausted));
    };
    tokio::time::timeout(Duration::from_secs(4), async { tokio::join!(respond, run) })
        .await.unwrap();
}

#[test]
fn initial_cdn_response_skips_bad_edges() {
    let response = |status, range| {
        Response::builder()
            .status(status)
            .header(CONTENT_RANGE, range)
            .body(())
            .unwrap()
    };
    let edges = [
        response(500, "bytes 0-9/100"),
        response(200, "bytes 0-9/100"),
        response(206, "bytes 1-9/100"),
        response(206, "bytes 0-10/100"),
        response(206, "bytes 0-9/100"),
    ];
    let accepted = |edge: &Response<()>| initial_cdn_range(edge, 10).ok();
    assert_eq!(edges[..4].iter().find_map(accepted), None);
    assert_eq!(edges.iter().find_map(accepted), Some((9, 100)));
    assert!(initial_cdn_range(&Response::new(()), 10).is_err());
}
