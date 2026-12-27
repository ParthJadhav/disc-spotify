use std::os::fd::AsRawFd;
// SOURCE_HOLD: isolated STOCK_ONLY derivative; old strict control stays immutable.
// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{airplay_crypto::{ReceiverKey, Session}, ffi};
use std::fmt::{self, Write as FmtWrite};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;
const OPERATION: Duration = Duration::from_millis(750);
pub(crate) const STARTUP_OPERATION: Duration = Duration::from_secs(4);
const SLICE: Duration = Duration::from_millis(25);
const STEPS: usize = 131_072;
const REQUEST_CAP: usize = 4096;
const RESPONSE_CAP: usize = 8192 + 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Error {
    EntropyAdmission, Crypto, Cancelled, Deadline, StepLimit, Io, Eof,
    Bounds, Framing, Status, Session, Transport, State, Epoch, Cseq, Destination,
}
impl Error {
    pub(crate) fn diagnostic(self) -> &'static str {
        match self {
            Self::EntropyAdmission => "entropy_admission", Self::Crypto => "crypto",
            Self::Cancelled => "cancelled", Self::Deadline => "deadline",
            Self::StepLimit => "step_limit", Self::Io => "io", Self::Eof => "eof",
            Self::Bounds => "bounds", Self::Framing => "framing", Self::Status => "status",
            Self::Session => "session", Self::Transport => "transport", Self::State => "state",
            Self::Epoch => "epoch", Self::Cseq => "cseq", Self::Destination => "destination",
        }
    }
}

// Caller must supply the actual native startup entropy admission, not a guess.
// This isolated bool is a call-graph precondition, NOT an entropy witness.
// Preparation has no sockets and is outside the network operation deadline:
// unchanged OpenSSL RAND/RSA/Cipher setup has no preemptible deadline.
pub(crate) fn prepare_after_entropy_admission(
    receiver: &ReceiverKey, admitted: bool, cancel: &AtomicBool,
) -> Result<Session, Error> {
    if cancel.load(Ordering::Acquire) { return Err(Error::Cancelled); }
    if !admitted { return Err(Error::EntropyAdmission); }
    let material = Session::create(receiver);
    if cancel.load(Ordering::Acquire) { return Err(Error::Cancelled); }
    material.map_err(|_| Error::Crypto)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Epoch {
    pub(crate) generation: u64,
    pub(crate) seq: u16,
    pub(crate) timestamp: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State { Opening, PeerRecordAcknowledged, FlushAcknowledged, Poisoned, Closed }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LoopbackEndpoint { port: u16 }
impl LoopbackEndpoint {
    pub(crate) fn address(self) -> SocketAddrV4 { SocketAddrV4::new(LOOPBACK, self.port) }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Endpoints {
    pub(crate) server: LoopbackEndpoint,
    pub(crate) control: LoopbackEndpoint,
    pub(crate) timing: LoopbackEndpoint,
    pub(crate) local_control: LoopbackEndpoint,
    pub(crate) local_timing: LoopbackEndpoint,
}

struct Buffer<const N: usize> { bytes: [u8; N], len: usize }
impl<const N: usize> Buffer<N> {
    fn new() -> Self { Self { bytes: [0; N], len: 0 } }
    fn append(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let end = self.len.checked_add(bytes.len()).ok_or(Error::Bounds)?;
        self.bytes.get_mut(self.len..end).ok_or(Error::Bounds)?.copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }
    fn bytes(&self) -> &[u8] { &self.bytes[..self.len] }
}
impl<const N: usize> fmt::Write for Buffer<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result { self.append(s.as_bytes()).map_err(|_| fmt::Error) }
}
fn base64(input: &[u8], out: &mut Buffer<REQUEST_CAP>) -> Result<(), Error> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for c in input.chunks(3) {
        let a = c[0]; let b = *c.get(1).unwrap_or(&0); let d = *c.get(2).unwrap_or(&0);
        out.append(&[
            ALPHABET[(a >> 2) as usize], ALPHABET[(((a & 3) << 4) | (b >> 4)) as usize],
            if c.len() > 1 { ALPHABET[(((b & 15) << 2) | (d >> 6)) as usize] } else { b'=' },
            if c.len() > 2 { ALPHABET[(d & 63) as usize] } else { b'=' },
        ])?;
    }
    Ok(())
}
fn correlation(material: &Session) -> u32 {
    let iv = material.iv();
    // Public, noncredential correlation. Zero maps to one; no RNG fallback.
    u32::from_be_bytes([iv[0], iv[1], iv[2], iv[3]]).max(1)
}
fn sdp(material: &Session, sid: u32) -> Result<Buffer<REQUEST_CAP>, Error> {
    let mut b = Buffer::new();
    write!(b, "v=0\r\no=iTunes {sid} 0 IN IP4 127.0.0.1\r\ns=iTunes\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 0 RTP/AVP 96\r\na=rtpmap:96 AppleLossless\r\na=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100\r\na=rsaaeskey:").map_err(|_| Error::Bounds)?;
    base64(material.wrapped_key(), &mut b)?;
    b.append(b"\r\na=aesiv:")?;
    base64(material.iv(), &mut b)?;
    b.append(b"\r\n")?;
    Ok(b)
}

// Startup-only numeric observation. Phase 1=connect,2=OPTIONS,3=ANNOUNCE,
// 4=SETUP plus validation,5=RECORD,6=complete,7=pre-handshake receiver readiness,8=initial volume.
// Timings are cumulative milliseconds;
// phase identifies completed entries, including real sub-millisecond zero values.
#[derive(Clone, Copy, Default)]
pub(crate) struct StartupTrace {
    pub phase: u8, pub error: u8, pub elapsed_ms: u64, pub completed_ms: [u64; 5],
}
fn elapsed_ms(started: Instant) -> u64 { started.elapsed().as_millis().min(u64::MAX as u128) as u64 }
pub(crate) fn startup_error_code(error: Error) -> u8 {
    match error {
        Error::EntropyAdmission=>1, Error::Crypto=>2, Error::Cancelled=>3,
        Error::Deadline=>4, Error::StepLimit=>5, Error::Io=>6, Error::Eof=>7,
        Error::Bounds=>8, Error::Framing=>9, Error::Status=>10, Error::Session=>11,
        Error::Transport=>12, Error::State=>13, Error::Epoch=>14, Error::Cseq=>15,
        Error::Destination=>16,
    }
}

struct Budget<'a> { end: Instant, cancel: &'a AtomicBool, stop: Option<&'a dyn Fn() -> bool>, steps: usize }
impl<'a> Budget<'a> {
    fn new(cancel: &'a AtomicBool) -> Self { Self::until(Instant::now() + OPERATION, cancel) }
    fn until(end: Instant, cancel: &'a AtomicBool) -> Self { Self { end, cancel, stop: None, steps: STEPS } }
    fn check(&mut self) -> Result<(), Error> {
        if self.cancel.load(Ordering::Acquire) || self.stop.is_some_and(|stop| stop()) {
            return Err(Error::Cancelled);
        }
        if Instant::now() >= self.end { return Err(Error::Deadline); }
        self.steps = self.steps.checked_sub(1).ok_or(Error::StepLimit)?;
        Ok(())
    }
    fn slice(&mut self) -> Result<Duration, Error> {
        self.check()?;
        let left = self.end.checked_duration_since(Instant::now()).ok_or(Error::Deadline)?;
        if left.is_zero() { return Err(Error::Deadline); }
        Ok(left.min(SLICE))
    }
}
fn transient(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}
fn local_port(socket: &UdpSocket) -> Result<LoopbackEndpoint, Error> {
    match socket.local_addr().map_err(|_| Error::Io)? {
        SocketAddr::V4(a) if *a.ip() == LOOPBACK && a.port() != 0 => Ok(LoopbackEndpoint { port: a.port() }),
        _ => Err(Error::Destination),
    }
}

#[derive(Clone, Copy)]
enum Method { Options, Announce, Setup, Record, SetParameter, Flush, Teardown }
impl Method {
    fn name(self) -> &'static str {
        match self { Self::Options => "OPTIONS", Self::Announce => "ANNOUNCE", Self::Setup => "SETUP",
            Self::Record => "RECORD", Self::SetParameter => "SET_PARAMETER", Self::Flush => "FLUSH", Self::Teardown => "TEARDOWN" }
    }
    // v2 DJ02: methods sent after SETUP established the Session token.
    fn session_bound(self) -> bool { matches!(self, Self::Record | Self::SetParameter | Self::Flush | Self::Teardown) }
}
struct SessionToken { bytes: [u8; 127], len: usize, timeout: Option<u32> }
impl SessionToken {
    fn value(&self) -> Result<&str, Error> {
        std::str::from_utf8(&self.bytes[..self.len]).map_err(|_| Error::Session)
    }
}
fn trim_ows(mut v: &[u8]) -> &[u8] {
    while v.first().is_some_and(|b| matches!(b, b' ' | b'\t')) { v = &v[1..]; }
    while v.last().is_some_and(|b| matches!(b, b' ' | b'\t')) { v = &v[..v.len() - 1]; }
    v
}
// Only locates Session in a COMPLETE C-validated header. No framing clone.
fn extract_session(header: &[u8]) -> Result<SessionToken, Error> {
    let mut found = None;
    for line in header.split(|b| *b == b'\n').skip(1) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(colon) = line.iter().position(|b| *b == b':') else { continue; };
        if !line[..colon].eq_ignore_ascii_case(b"Session") { continue; }
        if found.is_some() { return Err(Error::Session); }
        let value = trim_ows(&line[colon + 1..]);
        let mut parts = value.split(|b| *b == b';');
        let token = parts.next().ok_or(Error::Session)?;
        if token.is_empty() || token.len() > 127 || !token.iter().all(|b|
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
            return Err(Error::Session);
        }
        let timeout = if let Some(option) = parts.next() {
            let digits = option.strip_prefix(b"timeout=").ok_or(Error::Session)?;
            if digits.is_empty() { return Err(Error::Session); }
            let mut n = 0u32;
            for d in digits {
                if !d.is_ascii_digit() { return Err(Error::Session); }
                n = n.checked_mul(10).and_then(|v| v.checked_add((d - b'0') as u32)).ok_or(Error::Session)?;
            }
            if n == 0 { return Err(Error::Session); }
            Some(n)
        } else { None };
        if parts.next().is_some() { return Err(Error::Session); }
        let mut bytes = [0; 127]; bytes[..token.len()].copy_from_slice(token);
        found = Some(SessionToken { bytes, len: token.len(), timeout });
    }
    found.ok_or(Error::Session)
}
// STOCK_ONLY profile: the source-bound stock SETUP token is exactly "1".
// RECORD/FLUSH/TEARDOWN200 retain CSeq but may omit Session. Framing/status/
// matching CSeq and the one original TCP connection are admitted before this
// function. ABSENT is permitted only with that stored stock token. If present,
// the original strict parser still rejects duplicate/empty/malformed/wrong
// tokens, including optional timeout grammar. No arbitrary receiver policy.
fn stock_token(token: &SessionToken) -> Result<(), Error> {
    if token.bytes[..token.len] != *b"1" { return Err(Error::Session); }
    Ok(())
}
fn correlate(header: &[u8], expected: &SessionToken) -> Result<(), Error> {
    stock_token(expected)?;
    // Exact case-insensitive field-name recognition in the C-validated header,
    // never substring matching or searching the response body.
    let present = header.split(|b| *b == b'\n').skip(1).any(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(colon) = line.iter().position(|b| *b == b':') else { return false; };
        line[..colon].eq_ignore_ascii_case(b"Session")
    });
    if !present { return Ok(()); }
    let echoed = extract_session(header)?;
    if echoed.bytes[..echoed.len] != expected.bytes[..expected.len] { return Err(Error::Session); }
    Ok(())
}

// New fixed stock policy cases only. Inputs stand for already C-validated
// COMPLETE200/CSeq headers; this pure helper does not replace the C parser.
pub(crate) fn stock_policy_checks() -> [bool; 10] {
    let expected = match extract_session(b"RTSP/1.0 200 OK\r\nCSeq: 3\r\nSession: 1\r\n\r\n") {
        Ok(token) => token, Err(_) => return [false; 10],
    };
    let other = match extract_session(b"RTSP/1.0 200 OK\r\nCSeq: 3\r\nSession: 2\r\n\r\n") {
        Ok(token) => token, Err(_) => return [false; 10],
    };
    let bare = b"RTSP/1.0 200 OK\r\nCSeq: 4\r\n\r\n";
    [
        correlate(bare, &expected).is_ok(),
        correlate(b"RTSP/1.0 200 OK\r\nCSeq: 4\r\nSession: 1\r\n\r\n", &expected).is_ok(),
        correlate(b"RTSP/1.0 200 OK\r\nCSeq: 4\r\nSession: 2\r\n\r\n", &expected).is_err(),
        correlate(b"RTSP/1.0 200 OK\r\nCSeq: 4\r\nSession: 1\r\nsEsSiOn: 1\r\n\r\n", &expected).is_err(),
        correlate(b"RTSP/1.0 200 OK\r\nCSeq: 4\r\nSession: \r\n\r\n", &expected).is_err(),
        correlate(b"RTSP/1.0 200 OK\r\nCSeq: 4\r\nSession: 1;timeout=\r\n\r\n", &expected).is_err(),
        correlate(bare, &other).is_err(),
        correlate(b"RTSP/1.0 200 OK\r\nCSeq: 4\r\nsEsSiOn: 1\r\n\r\n", &expected).is_ok(),
        stock_token(&expected).is_ok(),
        stock_token(&other).is_err(),
    ]
}
struct Reply { bytes: [u8; RESPONSE_CAP], len: usize, frame: ffi::Response }
impl Reply {
    fn empty() -> Self {
        Self { bytes: [0; RESPONSE_CAP], len: 0, frame: ffi::Response::default() }
    }
}

// At most one request can own the TCP stream. Only a periodic OPTIONS can
// overlap audio. All other control messages still use a blocking exchange.
struct PendingOptions {
    started: Instant,
    end: Instant,
    steps: usize,
    reply: Reply,
}

// No Debug implementation: neither Session nor raw response enters diagnostics.
pub(crate) struct ControlSession {
    tcp: Option<TcpStream>, control: Option<UdpSocket>, timing: Option<UdpSocket>,
    state: State, cseq: u32, generation: u64, sid: u32,
    session: Option<SessionToken>, endpoints: Option<Endpoints>, cancel: Arc<AtomicBool>,
    options: Option<Box<PendingOptions>>,
    #[cfg(test)] write_chunk: usize,
}
impl ControlSession {
    // The ONLY production destination, supplied as a direct numeric V4 address.
    // Material must come from prepare_after_entropy_admission after real admission.
    pub(crate) fn open(
        material: &Session, epoch: Epoch, cancel: Arc<AtomicBool>,
    ) -> Result<Self, Error> {
        Self::open_at(SocketAddrV4::new(LOOPBACK, 5000), material, epoch, cancel, usize::MAX, Instant::now() + OPERATION)
    }
    #[cfg(test)]
    fn fixture_open(
        destination: SocketAddrV4, material: &Session, epoch: Epoch,
        cancel: Arc<AtomicBool>, write_chunk: usize,
    ) -> Result<Self, Error> {
        Self::fixture_open_until(destination, material, epoch, cancel, write_chunk, Instant::now() + OPERATION)
    }
    // v2 DJ01: caller-owned deadline (e.g. a DSCP request's first-byte deadline).
    #[cfg(test)]
    fn fixture_open_until(
        destination: SocketAddrV4, material: &Session, epoch: Epoch,
        cancel: Arc<AtomicBool>, write_chunk: usize, deadline: Instant,
    ) -> Result<Self, Error> {
        if *destination.ip() != LOOPBACK || destination.port() == 0 || destination.port() == 5000 {
            return Err(Error::Destination);
        }
        Self::open_at(destination, material, epoch, cancel, write_chunk, deadline)
    }
    fn open_at(
        destination: SocketAddrV4, material: &Session, epoch: Epoch,
        cancel: Arc<AtomicBool>, _write_chunk: usize, deadline: Instant,
    ) -> Result<Self, Error> {
        // Ordinary open retains its original cap. Only the explicit startup entry extends it.
        let deadline = deadline.min(Instant::now() + OPERATION);
        Self::open_at_traced(destination, material, epoch, cancel, _write_chunk, deadline, None, &mut StartupTrace::default(), Instant::now())
    }
    fn open_at_startup(
        destination: SocketAddrV4, material: &Session, epoch: Epoch,
        cancel: Arc<AtomicBool>, deadline: Instant, first: Instant, stop: &dyn Fn() -> bool, trace: &mut StartupTrace,
    ) -> Result<Self, Error> {
        let deadline = deadline.min(Instant::now() + STARTUP_OPERATION);
        Self::open_at_traced(destination, material, epoch, cancel, usize::MAX, deadline, Some(stop), trace, first)
    }
    fn open_at_traced(
        destination: SocketAddrV4, material: &Session, epoch: Epoch,
        cancel: Arc<AtomicBool>, _write_chunk: usize, deadline: Instant,
        stop: Option<&dyn Fn() -> bool>, trace: &mut StartupTrace, started: Instant,
    ) -> Result<Self, Error> {
        *trace = StartupTrace::default();
        trace.phase = 1;
        let flag = Arc::clone(&cancel);
        let mut budget = Budget::until(deadline, &flag);
        budget.stop = stop;
        let mut this = Self {
            tcp: None, control: None, timing: None, state: State::Opening, cseq: 0,
            generation: epoch.generation, sid: correlation(material), session: None,
            endpoints: None, cancel, options: None,
            #[cfg(test)] write_chunk: _write_chunk.max(1),
        };
        let result = (|| {
            budget.check()?;
            if *destination.ip() != LOOPBACK || destination.port() == 0 { return Err(Error::Destination); }
            #[cfg(not(test))]
            if destination.port() != 5000 { return Err(Error::Destination); }
            if epoch.generation == 0 { return Err(Error::Epoch); }
            // One connect attempt only, at most one 25-ms slice; never retry.
            let connected = TcpStream::connect_timeout(&SocketAddr::V4(destination), budget.slice()?);
            budget.check()?;
            let stream = connected.map_err(|e| if e.kind() == io::ErrorKind::TimedOut { Error::Deadline } else { Error::Io })?;
            this.tcp = Some(stream);
            let stream = this.tcp.as_ref().ok_or(Error::State)?;
            if stream.peer_addr().map_err(|_| Error::Io)? != SocketAddr::V4(destination) {
                return Err(Error::Destination);
            }
            match stream.local_addr().map_err(|_| Error::Io)? {
                SocketAddr::V4(a) if *a.ip() == LOOPBACK && a.port() != 0 => (),
                _ => return Err(Error::Destination),
            }
            stream.set_nodelay(true).map_err(|_| Error::Io)?;
            budget.check()?;
            let control = UdpSocket::bind(SocketAddrV4::new(LOOPBACK, 0));
            budget.check()?;
            this.control = Some(control.map_err(|_| Error::Io)?);
            let timing = UdpSocket::bind(SocketAddrV4::new(LOOPBACK, 0));
            budget.check()?;
            this.timing = Some(timing.map_err(|_| Error::Io)?);
            let cp = local_port(this.control.as_ref().ok_or(Error::State)?)?;
            let tp = local_port(this.timing.as_ref().ok_or(Error::State)?)?;
            trace.completed_ms[0] = elapsed_ms(started);
            trace.phase = 2;
            this.exchange(Method::Options, &[], &[], &mut budget)?;
            trace.completed_ms[1] = elapsed_ms(started);
            trace.phase = 3;
            let body = sdp(material, this.sid)?;
            budget.check()?;
            this.exchange(Method::Announce, &[], body.bytes(), &mut budget)?;
            trace.completed_ms[2] = elapsed_ms(started);
            trace.phase = 4;
            let mut extra = Buffer::<REQUEST_CAP>::new();
            write!(extra, "Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port={};timing_port={}\r\n", cp.port, tp.port).map_err(|_| Error::Bounds)?;
            let reply = this.exchange(Method::Setup, extra.bytes(), &[], &mut budget)?;
            let setup_token = extract_session(&reply.bytes[..reply.frame.header_bytes])?;
            stock_token(&setup_token)?; // Before storage/use in any post-SETUP request.
            this.session = Some(setup_token);
            if reply.frame.transport_present != 1 { return Err(Error::Transport); }
            let end = reply.frame.transport_offset.checked_add(reply.frame.transport_length).ok_or(Error::Bounds)?;
            let value = reply.bytes.get(reply.frame.transport_offset..end).filter(|_| end <= reply.frame.header_bytes).ok_or(Error::Bounds)?;
            let mut transport = ffi::Transport::default();
            // Nonoverlapping live input slice and live repr(C) output; admitted lengths.
            let code = unsafe { ffi::disc_transport_parse_value(value.as_ptr(), value.len(), &mut transport) };
            if code != 2 || transport.server_port == 0 || transport.control_port == 0 || transport.timing_port == 0
                || transport.mode_present > 1 || (transport.mode_present == 1 && transport.mode != 1) {
                return Err(Error::Transport);
            }
            this.endpoints = Some(Endpoints {
                server: LoopbackEndpoint { port: transport.server_port },
                control: LoopbackEndpoint { port: transport.control_port },
                timing: LoopbackEndpoint { port: transport.timing_port }, local_control: cp, local_timing: tp,
            });
            trace.completed_ms[3] = elapsed_ms(started);
            trace.phase = 5;
            let extra = rtp_info(epoch, true)?;
            this.exchange(Method::Record, extra.bytes(), &[], &mut budget)?;
            budget.check()?;
            trace.completed_ms[4] = elapsed_ms(started);
            trace.phase = 8;
            this.initial_volume(&mut budget)?;
            budget.check()?;
            trace.phase = 6;
            this.state = State::PeerRecordAcknowledged;
            Ok(())
        })();
        trace.elapsed_ms = elapsed_ms(started);
        if let Err(e) = result { trace.error = startup_error_code(e); this.poison(); return Err(e); }
        Ok(this)
    }
    // Explicit candidate-only opt-in; one fixed nonzero receiver volume after RECORD.
    // Stock may unmute at its cached local volume; this is not a loudness limiter.
    fn initial_volume(&mut self, budget: &mut Budget<'_>) -> Result<(), Error> {
        self.exchange(Method::SetParameter, b"Content-Type: text/parameters\r\n",
            b"volume: -24.000000\r\n", budget)?;
        Ok(())
    }
    fn request(&mut self, method: Method, extra: &[u8], body: &[u8]) -> Result<Buffer<REQUEST_CAP>, Error> {
        let next = self.cseq.checked_add(1).filter(|n| *n != 0).ok_or(Error::Cseq)?;
        let mut b = Buffer::new();
        if matches!(method, Method::Options) {
            write!(b, "OPTIONS * RTSP/1.0\r\n").map_err(|_| Error::Bounds)?;
        } else {
            write!(b, "{} rtsp://127.0.0.1/{} RTSP/1.0\r\n", method.name(), self.sid).map_err(|_| Error::Bounds)?;
        }
        write!(b, "CSeq: {next}\r\nUser-Agent: iTunes/7.6.2 (Windows; N;)\r\nClient-Instance: 56B29BB6CB904862\r\nDACP-ID: 56B29BB6CB904862\r\nActive-Remote: 1986535575\r\n").map_err(|_| Error::Bounds)?;
        if let Some(session) = &self.session {
            write!(b, "Session: {}\r\n", session.value()?).map_err(|_| Error::Bounds)?;
        }
        b.append(extra)?;
        if matches!(method, Method::Announce) { b.append(b"Content-Type: application/sdp\r\n")?; }
        write!(b, "Content-Length: {}\r\n\r\n", body.len()).map_err(|_| Error::Bounds)?;
        b.append(body)?;
        // Reserve before I/O; never reuse a number even when the send fails.
        self.cseq = next;
        Ok(b)
    }
    fn exchange(&mut self, method: Method, extra: &[u8], body: &[u8], budget: &mut Budget<'_>) -> Result<Reply, Error> {
        self.exchange_observed(method, extra, body, budget, &mut false)
    }
    fn exchange_observed(&mut self, method: Method, extra: &[u8], body: &[u8],
                         budget: &mut Budget<'_>, saw_reply: &mut bool) -> Result<Reply, Error> {
        self.send_request(method, extra, body, budget)?;
        let mut reply = Reply::empty();
        if !self.read_reply(method, budget, saw_reply, &mut reply, true)? { return Err(Error::State); }
        Ok(reply)
    }
    fn send_request(&mut self, method: Method, extra: &[u8], body: &[u8],
                    budget: &mut Budget<'_>) -> Result<(), Error> {
        budget.check()?;
        if self.options.is_some() { return Err(Error::State); }
        // v2 DJ02: a session-bound method is never sent without the SETUP token.
        if method.session_bound() {
            stock_token(self.session.as_ref().ok_or(Error::State)?)?;
        }
        self.no_unsolicited(budget)?;
        let request = self.request(method, extra, body)?;
        let stream = self.tcp.as_mut().ok_or(Error::State)?;
        let mut sent = 0;
        while sent < request.len {
            let slice = budget.slice()?;
            stream.set_write_timeout(Some(slice)).map_err(|_| Error::Io)?;
            budget.check()?;
            let end = request.len;
            #[cfg(test)] let end = end.min(sent.saturating_add(self.write_chunk));
            let result = stream.write(&request.bytes()[sent..end]);
            budget.check()?;
            match result {
                Ok(0) => return Err(Error::Eof), Ok(n) => sent += n,
                Err(e) if transient(&e) => (), Err(_) => return Err(Error::Io),
            }
        }
        Ok(())
    }
    // Both paths use the same bounded frame parser and correlation checks.
    // A nonblocking read keeps its partial frame and original budget on EAGAIN.
    fn read_reply(&mut self, method: Method, budget: &mut Budget<'_>, saw_reply: &mut bool,
                  reply: &mut Reply, wait: bool) -> Result<bool, Error> {
        let stream = self.tcp.as_mut().ok_or(Error::State)?;
        loop {
            budget.check()?;
            // Input and output do not overlap; enum returns are integer-safe.
            let code = unsafe { ffi::disc_rtsp_parse_response(reply.bytes.as_ptr(), reply.len, self.cseq, &mut reply.frame) };
            budget.check()?;
            match code {
                3 => {
                    if reply.frame.consumed != reply.len || reply.frame.header_bytes > 8192
                        || reply.frame.body_length > 4096 || reply.frame.cseq != self.cseq
                        || reply.frame.header_bytes.checked_add(reply.frame.body_length) != Some(reply.len)
                        || reply.frame.field_count > 32 {
                        return Err(Error::Framing);
                    }
                    if reply.frame.status_code != 200 { return Err(Error::Status); }
                    // v2 DJ02: correlate after framing and status; header bytes only.
                    if method.session_bound() {
                        let expected = self.session.as_ref().ok_or(Error::State)?;
                        correlate(&reply.bytes[..reply.frame.header_bytes], expected)?;
                    }
                    budget.check()?;
                    return Ok(true);
                }
                1 if reply.len < RESPONSE_CAP => (), _ => return Err(Error::Framing),
            }
            budget.check()?;
            let end = RESPONSE_CAP;
            #[cfg(test)] let end = end.min(reply.len.saturating_add(self.write_chunk));
            let remaining = &mut reply.bytes[reply.len..end];
            let result = if wait {
                stream.set_read_timeout(Some(budget.slice()?)).map_err(|_| Error::Io)?;
                budget.check()?;
                stream.read(remaining)
            } else {
                let n = unsafe { libc::recv(stream.as_raw_fd(), remaining.as_mut_ptr().cast(),
                                             remaining.len(), libc::MSG_DONTWAIT) };
                if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
            };
            budget.check()?;
            match result {
                Ok(0) => return Err(Error::Eof),
                Ok(n) => { *saw_reply = true; reply.len += n; }
                Err(e) if !wait && e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(e) if transient(&e) => (), Err(_) => return Err(Error::Io),
            }
        }
    }
    fn no_unsolicited(&self, budget: &mut Budget<'_>) -> Result<(), Error> {
        budget.check()?;
        let stream = self.tcp.as_ref().ok_or(Error::State)?;
        let mut byte = [0u8];
        let n = unsafe { libc::recv(stream.as_raw_fd(), byte.as_mut_ptr().cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
        let error = (n < 0).then(io::Error::last_os_error);
        budget.check()?;
        match n {
            0 => Err(Error::Eof),
            1.. => Err(Error::Framing),
            _ if error.is_some_and(|e| e.kind() == io::ErrorKind::WouldBlock) => Ok(()),
            _ => Err(Error::Io),
        }
    }

    pub(crate) fn flush(&mut self, epoch: Epoch) -> Result<(), Error> {
        self.flush_until(epoch, Instant::now() + OPERATION)
    }
    // v2 DJ01: caller deadline only shortens the 750-ms cap; it never extends it.
    pub(crate) fn flush_until(&mut self, epoch: Epoch, deadline: Instant) -> Result<(), Error> {
        let deadline = deadline.min(Instant::now() + OPERATION);
        let flag = Arc::clone(&self.cancel); let mut budget = Budget::until(deadline, &flag);
        let result = (|| {
            budget.check()?;
            if !matches!(self.state, State::PeerRecordAcknowledged | State::FlushAcknowledged) { return Err(Error::State); }
            if epoch.generation == 0 || epoch.generation != self.generation { return Err(Error::Epoch); }
            let extra = rtp_info(epoch, false)?;
            self.exchange(Method::Flush, extra.bytes(), &[], &mut budget)?;
            budget.check()?;
            self.state = State::FlushAcknowledged;
            Ok(())
        })();
        if result.is_err() { self.poison(); }
        result
    }
    // Receiver keepalive during a recorded session. The stock receiver's RTSP thread reuses a consumed select()
    // timeout and only OPTIONS rearms it (docs/research/receiver-spin.md, issue #28); without a periodic OPTIONS it
    // polls with a zero timeout for the rest of the track. Same exchange, CSeq and 750-ms cap as FLUSH; a failure
    // poisons the session like any other control fault.
    fn begin_options(&mut self, started: Instant, deadline: Instant) -> Result<(), Error> {
        let deadline = deadline.min(started + OPERATION);
        let flag = Arc::clone(&self.cancel); let mut budget = Budget::until(deadline, &flag);
        budget.stop = Some(&|| crate::CANCEL.load(Ordering::Acquire));
        let result = (|| {
            budget.check()?;
            if !matches!(self.state, State::PeerRecordAcknowledged | State::FlushAcknowledged) { return Err(Error::State); }
            self.send_request(Method::Options, &[], &[], &mut budget)?;
            budget.check()?;
            self.options = Some(Box::new(PendingOptions {
                started, end: deadline, steps: budget.steps, reply: Reply::empty(),
            }));
            Ok(())
        })();
        if result.is_err() { self.poison(); }
        result
    }
    fn progress_options(&mut self, deadline: Instant, wait: bool) -> Result<bool, Error> {
        let mut pending = self.options.take().ok_or(Error::State)?;
        let flag = Arc::clone(&self.cancel);
        let mut budget = Budget::until(pending.end.min(deadline), &flag);
        budget.stop = Some(&|| crate::CANCEL.load(Ordering::Acquire));
        budget.steps = pending.steps;
        match self.read_reply(Method::Options, &mut budget, &mut false, &mut pending.reply, wait) {
            Ok(false) => {
                pending.steps = budget.steps;
                self.options = Some(pending);
                Ok(false)
            }
            Ok(true) => Ok(true),
            Err(error) => {
                self.poison();
                Err(error)
            }
        }
    }
    // Explicit remote TEARDOWN only. A 200 is peer protocol ACK, not drain/restore.
    pub(crate) fn close(&mut self) -> Result<(), Error> {
        self.close_until(Instant::now() + OPERATION)
    }
    // v2 DJ01: as flush_until. An expired deadline poisons before any TEARDOWN.
    pub(crate) fn close_until(&mut self, deadline: Instant) -> Result<(), Error> {
        let deadline = deadline.min(Instant::now() + OPERATION);
        let flag = Arc::clone(&self.cancel); let mut budget = Budget::until(deadline, &flag);
        let result = (|| {
            budget.check()?;
            if !matches!(self.state, State::PeerRecordAcknowledged | State::FlushAcknowledged) { return Err(Error::State); }
            self.exchange(Method::Teardown, &[], &[], &mut budget)?;
            budget.check()?;
            Ok(())
        })();
        if result.is_err() { self.poison(); } else { self.close_fds(); self.state = State::Closed; }
        result
    }
    // Idle cancellation requires caller dispatch here or Drop; no hidden worker.
    pub(crate) fn shutdown_local(&mut self) { self.poison(); }
    pub(crate) fn state(&self) -> State { self.state }
    pub(crate) fn endpoints(&self) -> Result<Endpoints, Error> {
        if !matches!(self.state, State::PeerRecordAcknowledged | State::FlushAcknowledged) { return Err(Error::State); }
        self.endpoints.ok_or(Error::State)
    }
    fn close_fds(&mut self) {
        if let Some(stream) = self.tcp.take() { let _ = stream.shutdown(Shutdown::Both); }
        self.control.take(); self.timing.take(); self.session.take(); self.endpoints.take();
    }
    fn poison(&mut self) { self.close_fds(); self.state = State::Poisoned; }
}
impl Drop for ControlSession {
    fn drop(&mut self) { self.close_fds(); } // Local shutdown/close only; no exchange, retry or wait.
}
fn rtp_info(epoch: Epoch, range: bool) -> Result<Buffer<REQUEST_CAP>, Error> {
    let mut b = Buffer::new();
    if range { b.append(b"Range: npt=0-\r\n")?; }
    write!(b, "RTP-Info: seq={};rtptime={}\r\n", epoch.seq, epoch.timestamp).map_err(|_| Error::Bounds)?;
    Ok(b)
}


// Pure checks used by the existing helper --self-check; no sockets, crypto or sleeps.
pub(crate) fn startup_budget_checks() -> Result<usize, Error> {
    if OPERATION != Duration::from_millis(750) || STARTUP_OPERATION != Duration::from_secs(4) { return Err(Error::Bounds); }
    let cancel = AtomicBool::new(false); let stop = AtomicBool::new(false);
    let end = Instant::now() + STARTUP_OPERATION;
    let stopped = || stop.load(Ordering::Acquire);
    let mut budget = Budget::until(end, &cancel); budget.stop = Some(&stopped);
    budget.check()?;
    stop.store(true, Ordering::Release);
    if budget.check() != Err(Error::Cancelled) || budget.end != end { return Err(Error::State); }
    stop.store(false, Ordering::Release);
    budget.end = Instant::now();
    if budget.check() != Err(Error::Deadline) || startup_error_code(Error::Deadline) != 4 { return Err(Error::State); }
    Ok(3)
}
