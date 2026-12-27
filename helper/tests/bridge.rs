// Production bridge, synthetic loopback peers only. Never invokes helper main.
include!("../src/bridge.rs");
#[cfg(test)]
mod performance_tests {
    use super::*;
    #[test]
    fn keepalive_timing_counts_only_the_next_packet_and_resets_at_flush() {
        let mut timing = PacketTiming::default();
        let start = Instant::now();
        timing.keepalive(Duration::from_micros(200), None);
        timing.record(start, false);
        timing.record(start + Duration::from_millis(50), false);
        assert_eq!(timing.summary.max_after_keepalive_us, 0);
        timing.keepalive(Duration::from_millis(10), None);
        timing.record(start + Duration::from_millis(72), false);
        timing.record(start + Duration::from_millis(172), false);
        timing.keepalive(Duration::from_millis(3), Some(control::Error::Status));
        let mut counts = Accounting { timing: Some(timing), ..Accounting::default() };
        let mut line = String::from("{\"state\":5}\n");
        counts.append_timing(&mut line, PublicState::Failed);
        let parsed: serde_json::Value = serde_json::from_str(&line).unwrap();
        let summary = &parsed["sender"];
        assert_eq!(summary["keepalives"], 3);
        assert_eq!(summary["keepalive_error"], 10);
        assert_eq!(summary["max_keepalive_us"], 10_000);
        assert_eq!(summary["max_after_keepalive_us"], 22_000);
        assert_eq!(summary["max_gap_us"], 100_000);
        counts.reset_timing();
        let cleared = counts.timing.as_ref().unwrap();
        assert_eq!(cleared.summary.keepalives, 0);
        assert_eq!(cleared.summary.keepalive_error, 0);
        assert_eq!(cleared.summary.max_after_keepalive_us, 0);
    }
    #[test]
    fn locate_long_holds_at_the_padded_stop_packet_or_inside_the_track() {
        for (during, end, peak_packet) in [(23, 160, 3), (170, 160, 2)] {
            let mut timing = PacketTiming::default();
            let start = Instant::now();
            timing.record(start, false);
            timing.record(start + Duration::from_millis(during), false);
            assert_eq!(timing.summary.padded_stop_gap_us, 0);
            timing.record(start + Duration::from_millis(during + end), true);
            assert_eq!(timing.summary.max_gap_packet, peak_packet);
            assert_eq!(timing.summary.padded_stop_gap_us, end * 1000);
            assert_eq!(timing.summary.over_100_ms, if during > 100 { 2 } else { 1 });
        }
    }
    #[test]
    fn packet_timing_counts_strict_thresholds_and_excludes_seek_holds() {
        let mut timing = PacketTiming::default();
        let mut now = Instant::now();
        timing.record(now, false);
        for gap in [500, 1000, 30_000, 30_001, 100_000, 100_001] {
            now += Duration::from_micros(gap);
            timing.record(now, false);
        }
        let summary = timing.summary;
        assert_eq!((summary.packets, summary.span_us, summary.max_gap_us), (7, 261_502, 100_001));
        assert_eq!((summary.under_1_ms, summary.over_30_ms, summary.over_100_ms), (1, 3, 1));
        let mut counts = Accounting {timing: Some(timing), ..Accounting::default()};
        let mut line = String::from("{\"state\":3}\n");
        counts.append_timing(&mut line, PublicState::Flushed);
        let parsed: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed["sender"]["packets"], 7);
        counts.reset_timing();
        let timing = counts.timing.as_mut().unwrap();
        timing.record(now + Duration::from_secs(4), false);
        assert_eq!((timing.summary.packets, timing.summary.span_us), (1, 0));
        assert_eq!(timing.summary.max_gap_us, 0);
    }

    #[test]
    fn packet_timing_cannot_grow_a_full_report_or_change_the_default() {
        let mut line = String::from("{\"state\":4}\n");
        let original = line.clone();
        Accounting::default().append_timing(&mut line, PublicState::Stopped);
        assert_eq!(line, original);
        let mut timer = PacketTiming::default();
        timer.record(Instant::now(), false);
        let counts = Accounting {timing: Some(timer), ..Accounting::default()};
        counts.append_timing(&mut line, PublicState::Listening);
        assert_eq!(line, original);
        let mut full = format!("{{\"test\":\"{}\"}}\n", "x".repeat(1000));
        let before = full.clone();
        counts.append_timing(&mut full, PublicState::Stopped);
        assert_eq!(full, before);
    }
    #[test]
    fn client_is_disconnected_before_waiting_for_publisher_teardown() {
        use std::io::{Read, Write};
        struct Publisher(UnixStream);
        impl Drop for Publisher {
            fn drop(&mut self) {
                // No timing dependency. The real join could block here.
                self.0.set_nonblocking(true).unwrap();
                assert_eq!(self.0.read(&mut [0u8; 1]).unwrap(), 0);
                assert_eq!(self.0.write(b"next").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
            }
        }
        let (stream, mut client) = UnixStream::pair().unwrap();
        let end = Instant::now() + Duration::from_secs(1);
        assert!(helper_ack(&stream, DATA, end, &AtomicBool::new(false)).is_ok());
        let mut ack = [0u8; 12];
        client.read_exact(&mut ack).unwrap();
        assert_eq!(ack, dscp_wire::header(DATA | 0x80, 0));
        disconnect_client(stream, Some(Publisher(client)));
    }
    #[test]
    fn start_watch_leaves_pipelined_data_intact_and_detects_shutdown() {
        use std::io::{Read, Write};
        let (mut stream, mut client) = UnixStream::pair().unwrap();
        assert!(!start_cancelled(&stream));
        client.write_all(b"queued").unwrap();
        assert!(!start_cancelled(&stream));
        client.shutdown(std::net::Shutdown::Both).unwrap();
        assert!(start_cancelled(&stream));
        let mut buf = [0; 6];
        stream.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"queued");
    }

    fn bound_receiver() -> std::net::TcpListener {
        use std::os::fd::FromRawFd;
        // Reserve a loopback port without listening so refusal is deterministic.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
        assert!(fd >= 0);
        let listener = unsafe { std::net::TcpListener::from_raw_fd(fd) };
        let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        addr.sin_family = libc::AF_INET as _;
        addr.sin_addr.s_addr = u32::from_ne_bytes(std::net::Ipv4Addr::LOCALHOST.octets());
        assert_eq!(unsafe {
            libc::bind(fd, std::ptr::addr_of!(addr).cast(), std::mem::size_of_val(&addr) as _)
        }, 0);
        listener
    }

    fn read_options(listener: &std::net::TcpListener) -> std::net::TcpStream {
        use std::io::Read;
        let mut ready = libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        assert_eq!(unsafe { libc::poll(&mut ready, 1, 2000) }, 1);
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
            assert!(request.len() < 4096);
        }
        assert!(request.starts_with(b"OPTIONS * RTSP/1.0\r\n"));
        assert!(request.windows(11).any(|part| part == b"\r\nCSeq: 1\r\n"));
        stream
    }
    #[test]
    fn replacement_helper_switches_modes_only_for_a_refused_connection() {
        use std::io::Write;
        for (listening, status) in [(true, 200), (true, 503), (false, 200)] {
            let listener = bound_receiver();
            let port = listener.local_addr().unwrap().port();
            let start = || {
                assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 1) }, 0);
                let receiver = listener.try_clone().unwrap();
                std::thread::spawn(move || {
                    let mut stream = read_options(&receiver);
                    write!(stream, "RTSP/1.0 {status} Test\r\nCSeq: 1\r\n\r\n").unwrap();
                })
            };
            let mut peer = listening.then(start);
            let mut switches = 0;
            let mut trace = control::StartupTrace::default();
            let result = activate_stock_with(port, &mut trace, |_| {
                switches += 1;
                if peer.is_none() { peer = Some(start()); }
                Ok(())
            });
            peer.unwrap().join().unwrap();
            assert_eq!(switches, i32::from(!listening));
            assert_eq!(result.is_ok(), status == 200);
            assert_eq!(trace.phase, 7);
            assert_eq!(trace.error, if status == 200 { 0 } else { 10 });
            listener.set_nonblocking(true).unwrap();
            assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        }
        let listener = bound_receiver();
        let port = listener.local_addr().unwrap().port();
        for (fault, error) in [(Fault::Ownership, 6), (Fault::Deadline, 4), (Fault::Cancelled, 3)] {
            let mut trace = control::StartupTrace::default();
            let result = activate_stock_with(port, &mut trace, |_| Err(fault));
            assert!(matches!(result, Err(actual) if actual.code() == fault.code()));
            assert_eq!((trace.phase, trace.error), (7, error));
        }
    }

    #[test]
    fn readiness_reconnects_only_once_before_the_first_reply_byte() {
        use std::io::Write;
        for case in ["empty", "reset", "twice", "partial", "cancel"] {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let receiver = listener.try_clone().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let peer_stop = stop.clone();
            let server = std::thread::spawn(move || {
                let mut first = read_options(&receiver);
                match case {
                    "partial" => first.write_all(b"RTSP/1.0 200").unwrap(),
                    "cancel" => peer_stop.store(true, Ordering::Release),
                    "reset" => {
                        let how = libc::linger { l_onoff: 1, l_linger: 0 };
                        assert_eq!(unsafe { libc::setsockopt(first.as_raw_fd(), libc::SOL_SOCKET,
                            libc::SO_LINGER, (&how as *const libc::linger).cast(),
                            std::mem::size_of_val(&how) as _) }, 0);
                    }
                    _ => {}
                }
                drop(first);
                if !matches!(case, "partial" | "cancel") {
                    let mut second = read_options(&receiver);
                    if case != "twice" {
                        second.write_all(b"RTSP/1.0 200 OK\r\nCSeq: 1\r\n\r\n").unwrap();
                    }
                }
            });
            let result = control::sender_receiver_options(listener.local_addr().unwrap().port(),
                &CANCEL, Instant::now() + ACTIVATION_CAP, Some(&|| stop.load(Ordering::Acquire)),
                || panic!("never switch modes after connect"));
            server.join().unwrap();
            listener.set_nonblocking(true).unwrap();
            assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
            if case == "cancel" { assert!(matches!(result, Err(control::Error::Cancelled))); }
            assert_eq!(result.is_ok(), matches!(case, "empty" | "reset"), "{case}");
        }
    }

    #[test]
    fn receiver_refusal_retries_once_activated_only_for_a_live_start() {
        use std::net::Shutdown;
        for abandoned in [false, true] {
            let listener = bound_receiver();
            let (stream, client) = UnixStream::pair().unwrap();
            let mut activations = 0;
            let cancel = AtomicBool::new(false);
            let result = control::receiver_ready_connect(
                listener.local_addr().unwrap(), &cancel, Instant::now() + Duration::from_secs(1),
                Some(&|| start_cancelled(&stream)), || {
                    activations += 1;
                    if abandoned { client.shutdown(Shutdown::Both).unwrap(); }
                    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 1) }, 0);
                    Ok(())
                },
            );
            assert_eq!(activations, 1);
            listener.set_nonblocking(true).unwrap();
            if abandoned {
                assert!(matches!(result, Err(control::Error::Cancelled)));
                assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
            } else {
                assert!(result.is_ok());
                assert!(listener.accept().is_ok());
            }
        }
    }

    #[test]
    fn keepalive_uses_the_original_deadline_even_while_data_keeps_arriving() {
        use std::io::Write;
        let (mut control, mut peer, _udp) = control::synthetic_idle();
        let (stream, mut writer) = UnixStream::pair().unwrap();
        let mut storage = [0u8; dscp_wire::PCM_BYTES];
        let mut timing = Some(PacketTiming::default());
        let end = Instant::now() + Duration::from_millis(100);
        control.sender_keepalive(end, &mut timing).ok().unwrap();
        peer.write_all(b"RTSP/1.0 200 OK\r\nCSeq: 6\r\n").unwrap();
        let data = [dscp_wire::header(DATA, 4).as_slice(), &[0; 4]].concat();
        writer.write_all(&data).unwrap();
        let first = request(&stream, Instant::now() + IDLE_CAP, Some((&mut control, &mut timing)), &mut storage);
        assert!(matches!(first, Ok((DATA, _, _, _))));
        assert_eq!(timing.as_ref().unwrap().summary.keepalives, 0);
        std::thread::sleep(end.saturating_duration_since(Instant::now()) + Duration::from_millis(2));
        writer.write_all(&data).unwrap();
        let late = request(&stream, Instant::now() + IDLE_CAP, Some((&mut control, &mut timing)), &mut storage);
        assert!(matches!(late, Err(Fault::Control)));
        assert_eq!(control.state(), control::State::Poisoned);
        assert_eq!(timing.unwrap().summary.keepalive_error, 4);
    }

    #[test]
    fn keepalive_expiring_during_packetization_prevents_a_late_datagram() {
        let (mut control, _peer, sink) = control::synthetic_idle();
        let mut timing = Some(PacketTiming::default());
        let deadline = Instant::now() + Duration::from_millis(60);
        control.sender_keepalive(deadline, &mut timing).ok().unwrap();
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(2));
        let result = control.sender_datagram(&[0; 1424], &mut timing);
        assert!(matches!(result, Err(Fault::Control)));
        assert_eq!(control.state(), control::State::Poisoned);
        assert_eq!(timing.unwrap().summary.keepalive_error, 4);
        sink.set_nonblocking(true).unwrap();
        assert_eq!(sink.recv_from(&mut [0; 1]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn fragmented_keepalive_still_checks_status_sequence_and_exact_framing() {
        use std::io::Write;
        for (suffix, expected) in [
            ("6\r\n\r\n", 0),
            ("7\r\n\r\n", 9),
            ("6\r\n\r\nextra", 9),
            ("6\r\nContent-Length: 4097\r\n\r\n", 9),
        ] {
            let (mut control, mut peer, _udp) = control::synthetic_idle();
            let mut timing = Some(PacketTiming::default());
            let end = Instant::now() + IO_CAP;
            control.sender_keepalive(end, &mut timing).ok().unwrap();
            peer.write_all(b"RTSP/1.0 200 OK\r\nCSeq: ").unwrap();
            control.sender_options(end, false, &mut timing).ok().unwrap();
            assert_eq!(timing.as_ref().unwrap().summary.keepalives, 0);
            peer.write_all(suffix.as_bytes()).unwrap();
            let result = control.sender_options(end, true, &mut timing);
            assert_eq!(result.is_ok(), expected == 0, "{suffix:?}");
            assert_eq!(control.sender_cseq(), 6);
            assert_eq!(control.state() == control::State::Poisoned, expected != 0);
            let summary = timing.unwrap().summary;
            assert_eq!(summary.keepalives, 1);
            assert_eq!(summary.keepalive_error, expected);
        }
    }

    #[test]
    fn idle_stream_is_terminal_with_the_existing_deadline_code() {
        let (mut control,_peer,_udp)=control::synthetic_idle();
        let (stream,_hold)=UnixStream::pair().unwrap();stream.set_nonblocking(true).unwrap();
        let mut storage = [0u8; dscp_wire::PCM_BYTES];
        let result=request(&stream,Instant::now()+Duration::from_millis(20),Some((&mut control, &mut None)), &mut storage);
        assert!(matches!(result,Err(Fault::StreamIdle)));
        assert_eq!(Fault::StreamIdle.code(),Fault::Deadline.code());
    }
    #[test]
    fn timing_is_drained_and_validated_resend_is_still_refused() {
        let (mut control,_peer,udp)=control::synthetic_idle();
        let endpoints=control.endpoints().ok().unwrap();
        for _ in 0..4 {udp.send_to(b"timing",endpoints.local_timing.address()).unwrap();}
        control.sender_poll_control(&mut None).ok().unwrap();
        let mut byte=[0u8];
        let pending=unsafe{libc::recv(control.synthetic_timing_fd(),byte.as_mut_ptr().cast(),1,libc::MSG_PEEK|libc::MSG_DONTWAIT)};
        assert_eq!(pending,-1);assert_eq!(io::Error::last_os_error().kind(),io::ErrorKind::WouldBlock);
        udp.send_to(&[0x80,0xd5,0,1,0,1,0,1],endpoints.local_control.address()).unwrap();
        assert!(matches!(control.sender_poll_control(&mut None),Err(Fault::ResendRequired)));
        assert!(control.sender_poll_control(&mut None).is_ok());
    }
    #[test]
    fn audio_blocks_reuse_one_buffer_without_reading_into_the_next_request() {
        use std::io::{Read, Write};
        let (mut control, _peer, _udp) = control::synthetic_idle();
        let (stream, mut writer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut storage = [0xa5u8; dscp_wire::PCM_BYTES];
        let address = storage.as_ptr();
        let blocks = [(DATA, dscp_wire::PCM_BYTES), (DATA, 4), (FLUSH, 0), (DATA, 1408), (STOP, 0)];
        let mut frames = Vec::new();
        for (i, (op, len)) in blocks.iter().copied().enumerate() {
            frames.extend(dscp_wire::header(op, len));
            frames.extend((0..len).map(|j| (j + i) as u8));
        }
        writer.write_all(&frames).unwrap();
        for (i, (expected, len)) in blocks.iter().copied().enumerate() {
            let (op, body, end, first) = request(&stream, Instant::now() + IDLE_CAP, Some((&mut control, &mut None)), &mut storage).ok().unwrap();
            assert_eq!(op, expected);
            assert_eq!(end - first, IO_CAP);
            assert_eq!(body.len(), len);
            assert!(body.iter().enumerate().all(|(j, b)| *b == (j + i) as u8));
            if op == DATA {
                assert_eq!(body.as_ptr(), address, "DATA allocated a separate payload");
            }
            helper_ack(&stream, op, end, &CANCEL).ok().unwrap();
            let mut ack = [0; dscp_wire::HEADER];
            writer.read_exact(&mut ack).unwrap();
            assert_eq!(ack, dscp_wire::header(op | 0x80, 0));
        }
    }

    #[test]
    fn one_header_byte_starts_the_short_request_budget() {
        use std::io::Write;
        let (mut control, _peer, _udp) = control::synthetic_idle();
        let (stream, mut writer) = UnixStream::pair().unwrap();
        writer.write_all(b"D").unwrap();
        let started = Instant::now();
        let mut storage = [0u8; dscp_wire::PCM_BYTES];
        let result = request(&stream, started + Duration::from_secs(3), Some((&mut control, &mut None)), &mut storage);
        assert!(matches!(result, Err(Fault::Deadline)));
        assert!(started.elapsed() >= IO_CAP);
    }

    #[test]
    fn split_start_and_pcm_frames_stay_aligned() {
        use std::io::Write;
        let (stream, mut writer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let start = [0x44, 0xac, 0, 0, 2, 0, 1, 0];
        let header = dscp_wire::header(START, start.len());
        writer.write_all(&header[..3]).unwrap();
        let send = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            writer.write_all(&header[3..]).unwrap();
            writer.write_all(&start).unwrap();
            writer.write_all(&dscp_wire::header(DATA, 8)).unwrap();
            writer.write_all(&[5, 6]).unwrap();
            std::thread::sleep(Duration::from_millis(10));
            writer.write_all(&[7, 8, 9, 10, 11, 12]).unwrap();
        });
        let mut storage = [0; dscp_wire::PCM_BYTES];
        let idle = Instant::now() + IDLE_CAP;
        let (op, body, _, _) = request(&stream, idle, None, &mut storage).ok().unwrap();
        assert_eq!((op, body), (START, &start[..]));
        let (op, body, _, _) = request(&stream, idle, None, &mut storage).ok().unwrap();
        assert_eq!((op, body), (DATA, &[5, 6, 7, 8, 9, 10, 11, 12][..]));
        send.join().unwrap();
    }

    #[test]
    fn invalid_headers_and_truncated_data_cannot_publish_old_samples() {
        use std::io::Write;
        let mut invalid = dscp_wire::header(DATA, 4);
        invalid[6] = 1;
        for h in [dscp_wire::header(DATA, 0), dscp_wire::header(DATA, 4100),
                  dscp_wire::header(DATA, 7), invalid, dscp_wire::header(DATA, 8)] {
            let (stream, mut writer) = UnixStream::pair().unwrap();
            let mut storage = [0xa5; dscp_wire::PCM_BYTES];
            writer.write_all(&h).unwrap();
            writer.write_all(&[0; 4]).unwrap();
            drop(writer);
            let result = request(&stream, Instant::now() + IO_CAP, None, &mut storage);
            assert!(matches!(result, Err(Fault::Dscp)));
        }
    }

    #[test]
    fn receiver_refusal_wins_over_ready_pcm() {
        use std::io::{Read, Write};
        let (mut control, _peer, udp) = control::synthetic_idle();
        let endpoints = control.endpoints().ok().unwrap();
        let (mut stream, mut writer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let h = dscp_wire::header(DATA, 4);
        writer.write_all(&h).unwrap();
        writer.write_all(&[1, 2, 3, 4]).unwrap();
        udp.send_to(&[0x80, 0xd5, 0, 1, 0, 1, 0, 1], endpoints.local_control.address()).unwrap();
        let mut storage = [0; dscp_wire::PCM_BYTES];
        let result = request(&stream, Instant::now() + IO_CAP, Some((&mut control, &mut None)), &mut storage);
        assert!(matches!(result, Err(Fault::ResendRequired)));
        let mut untouched = [0; dscp_wire::HEADER];
        stream.read_exact(&mut untouched).unwrap();
        assert_eq!(untouched, h);
    }

    #[test]
    fn ack_obeys_cancellation_and_backpressure_without_duplicate_writes() {
        use std::io::{Read, Write};
        let (mut stream, mut peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let cancel = AtomicBool::new(true);
        let ack = |end| helper_ack(&stream, DATA, end, &cancel);
        assert!(matches!(ack(Instant::now() + IO_CAP), Err(Fault::Cancelled)));
        cancel.store(false, Ordering::Release);
        assert!(matches!(ack(Instant::now()), Err(Fault::Deadline)));
        assert_eq!(peer.read(&mut [0]).unwrap_err().kind(), io::ErrorKind::WouldBlock);

        let mut queued = 0;
        loop {
            match stream.write(&[1; 4096]) {
                Ok(n) if n > 0 => queued += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                _ => panic!("could not fill the local socket"),
            }
        }
        let end = Instant::now() + Duration::from_millis(30);
        assert!(matches!(helper_ack(&stream, DATA, end, &cancel), Err(Fault::Deadline)));
        assert!(Instant::now() >= end);
        peer.set_nonblocking(false).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let drain = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            let mut bytes = Vec::new();
            peer.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes.len(), queued + dscp_wire::HEADER);
            assert_eq!(&bytes[queued..], &dscp_wire::header(DATA | 0x80, 0));
        });
        helper_ack(&stream, DATA, Instant::now() + IO_CAP, &cancel).ok().unwrap();
        drop(stream);
        drain.join().unwrap();
    }
}
