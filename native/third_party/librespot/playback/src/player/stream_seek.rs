//! Check time to decoded audio when only a prefix is available.
//! Loopback only. No account, decryption key, speaker or device is involved.
use super::*;
use std::{io::Cursor, time::Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

mod fixture {
    use symphonia::core;
    include!("../../../../fixtures/long_seek.rs");
}

#[derive(Clone, Copy)]
struct Link {
    delay_ms: u64,
    kib_s: u64,
}

impl Link {
    async fn send(self, socket: &mut TcpStream, bytes: &[u8]) {
        let start = tokio::time::Instant::now();
        let mut sent = 0;
        for chunk in bytes.chunks(16 * 1024) {
            sent += chunk.len() as u64;
            if self.kib_s > 0 {
                let due = start + Duration::from_micros(sent * 1_000_000 / (self.kib_s * 1024));
                if due > tokio::time::Instant::now() {
                    tokio::time::sleep_until(due).await;
                }
            }
            socket.write_all(chunk).await.unwrap();
        }
    }
}

async fn requested_end(socket: &mut TcpStream, first: usize, size: usize) -> usize {
    let mut request = [0; 4096];
    let mut used = 0;
    while !request[..used].ends_with(b"\r\n\r\n") {
        let n = socket.read(&mut request[used..]).await.unwrap();
        assert_ne!(n, 0, "incomplete or oversized request");
        used += n;
    }
    let text = std::str::from_utf8(&request[..used])
        .unwrap()
        .to_ascii_lowercase();
    let range = text
        .lines()
        .find_map(|line| line.strip_prefix("range: bytes="))
        .unwrap();
    let (start, last) = range.split_once('-').unwrap();
    assert_eq!(
        start.parse::<usize>().unwrap(),
        first,
        "hole or duplicate range"
    );
    let last = last.parse::<usize>().unwrap();
    assert!(first <= last && last < size);
    last + 1
}

async fn serve(
    server: TcpListener,
    bytes: &[u8],
    link: Link,
    start: oneshot::Receiver<()>,
) -> usize {
    let size = bytes.len();
    let mut first = 0;
    let mut requests = 0;
    let mut start = Some(start);
    while first < size {
        let (mut socket, _) = server.accept().await.unwrap();
        socket.set_nodelay(true).unwrap();
        let end = requested_end(&mut socket, first, size).await;
        if first != 0 && link.delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(link.delay_ms)).await;
        }
        let response = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {first}-{}/{size}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            end - 1,
            end - first
        );
        socket.write_all(response.as_bytes()).await.unwrap();
        if let Some(wait) = start.take() {
            // Hold half the initial transfer until the decoder is ready.
            // The measurement starts with the same bytes sent in every run.
            assert_eq!(end, 240 * 1024);
            first = end / 2;
            socket.write_all(&bytes[..first]).await.unwrap();
            wait.await.unwrap();
        }
        link.send(&mut socket, &bytes[first..end]).await;
        first = end;
        requests += 1;
    }
    requests
}

fn samples(decoder: &mut SymphoniaDecoder) -> Vec<(u32, Vec<f64>)> {
    (0..4)
        .map(|_| {
            let (position, packet) = decoder.next_packet().unwrap().unwrap();
            (position.position_ms, packet.samples().unwrap().to_vec())
        })
        .collect()
}

async fn check(restore: bool, seconds: u64, link: Link) {
    let (raw, frames) = fixture::long_track(
        include_bytes!("../../../../fixtures/seek-320k.ogg"),
        seconds,
    );
    let duration = (frames * 1000 / 44100) as u32;
    let target = duration * 9 / 10;
    let mut reference = SymphoniaDecoder::new_strict(Cursor::new(raw.clone())).unwrap();
    reference.bind_play_request(17, 0).unwrap();
    let landing = reference.seek(target).unwrap();
    // The generated stream has at most 1,024 frames per audio packet.
    assert!(landing <= target && target - landing <= 24);
    let expected = samples(&mut reference);
    drop(reference);

    let mut bytes = vec![0; SPOTIFY_OGG_HEADER_END as usize];
    bytes.extend_from_slice(&raw);
    drop(raw);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let size = bytes.len();
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let (ready, start) = oneshot::channel();
    let play = async {
        let (file, complete) = AudioFile::loopback_fixture(port, 40 * 1024).await.unwrap();
        let loader = file.get_stream_loader_controller().unwrap();
        let (decoder, count, elapsed) = tokio::task::spawn_blocking(move || {
            let source = Subfile::new(
                AudioDecrypt::new(None, file),
                SPOTIFY_OGG_HEADER_END,
                size as u64,
            )
            .unwrap();
            let mut decoder = SymphoniaDecoder::new_native_spotify_stream(source).unwrap();
            loader.set_stream_mode();
            if !restore {
                decoder.bind_play_request(17, 0).unwrap();
                decoder.next_packet().unwrap().unwrap();
            }
            assert!(!loader.range_to_end_available());
            let since = Instant::now();
            ready.send(()).unwrap();
            let actual = if restore {
                decoder.bind_play_request(17, target)
            } else {
                decoder.seek(target)
            }
            .unwrap();
            let got = samples(&mut decoder);
            let elapsed = since.elapsed().as_micros();
            assert_eq!(actual, landing);
            assert!(got == expected, "post-seek timestamps or samples changed");
            let count: usize = got.iter().map(|(_, pcm)| pcm.len()).sum();
            assert!(count > 0);
            assert!(decoder.structural_evidence().is_none());
            while decoder.next_packet().unwrap().is_some() {}
            let proof = decoder.structural_evidence().unwrap();
            assert!(proof.exhausted_after_seek_for(17));
            assert!(!proof.complete_for(17));
            (decoder, count, elapsed)
        })
        .await
        .unwrap();
        let mut stored = Vec::new();
        complete.await.unwrap().read_to_end(&mut stored).unwrap();
        assert!(
            stored == bytes,
            "stored stream differs from the served bytes"
        );
        drop(decoder);
        (count, elapsed)
    };
    let (requests, (count, elapsed)) = tokio::time::timeout(Duration::from_secs(35), async {
        tokio::join!(serve(server, &bytes, link, start), play)
    })
    .await
    .unwrap();
    assert!(requests > 1);
    if link.kib_s != 0 {
        let action = if restore { "restore" } else { "seek" };
        println!(
            "stream_fixture action={action} seconds={seconds} delay_ms={} kib_s={} bytes={size} requests={requests} target_ms={target} landed_ms={landing} pcm_samples={count} elapsed_us={elapsed}",
            link.delay_ms, link.kib_s
        );
    }
}

#[tokio::test]
async fn partial_download_seek_and_restore_match_replay() {
    if std::env::var("DISC_MIPS_STREAM_TIMING").as_deref() == Ok("1") {
        check(
            false,
            180,
            Link {
                delay_ms: 120,
                kib_s: 4096,
            },
        )
        .await;
        check(
            true,
            60,
            Link {
                delay_ms: 180,
                kib_s: 512,
            },
        )
        .await;
    } else {
        let local = Link {
            delay_ms: 0,
            kib_s: 0,
        };
        check(false, 32, local).await;
        check(true, 32, local).await;
    }
}
