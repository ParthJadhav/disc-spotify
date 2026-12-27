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
    let directory = tempfile::tempdir().unwrap();
    let (writer, read_file) = create_audio_spool(size as u64, directory.path()).unwrap();
    let cancellation = LoadCancellation::new();
    let shared = Arc::new(AudioFileShared {
        cancellation: cancellation.clone(),
        cdn_url: String::new(),
        file_size: size,
        bytes_per_second: 1,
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
