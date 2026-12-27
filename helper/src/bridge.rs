// SOURCE CANDIDATE: resident stock-owned DSCP bridge; ROOT alone builds/runs.
// Derived from retained noncapture bridge-v1.rs. No diagnostic FD194/195 use.
// No private key, Spotify, decoder, physical device or complete adapter-health claim.
#[cfg(not(target_os = "linux"))]
compile_error!("The confined sender profile requires Linux.");

#[path = "airplay_crypto.rs"]
mod airplay_crypto;
#[path = "../../native/service/src/dscp_wire.rs"]
mod dscp_wire;
#[path = "../../native/service/src/helper_timing.rs"]
mod helper_timing;
#[path = "dacp.rs"]
mod dacp;

mod ffi {
    use std::ffi::{c_int, c_uint, c_void};
    // Exact repr(C) shapes/declarations transcribed from pinned v2 src/lib.rs.
    #[repr(C)]
    #[derive(Default)]
    pub(super) struct Response {
        pub status_code: u32, pub cseq: u32, pub field_count: u32,
        pub content_length_present: u8, pub transport_present: u8,
        pub header_bytes: usize, pub body_length: usize, pub consumed: usize,
        pub transport_offset: usize, pub transport_length: usize,
    }
    #[repr(C)]
    #[derive(Default)]
    pub(super) struct Transport {
        pub server_port: u16, pub control_port: u16, pub timing_port: u16,
        pub mode_present: u8, pub mode: c_uint,
    }
    #[repr(C)]
    pub(super) struct Packetizer {
        pub carry: [u8; 1404], pub frames: usize, pub state: c_uint,
    }
    pub(super) type Emit = unsafe extern "C" fn(*mut c_void, *const u8, usize, usize) -> c_int;
    #[link(name = "disc_airplay_native_decoder_join_sim_v2", kind = "static")]
    unsafe extern "C" {
        pub(super) fn disc_rtsp_parse_response(p: *const u8, n: usize, cseq: u32, out: *mut Response) -> c_uint;
        pub(super) fn disc_transport_parse_value(p: *const u8, n: usize, out: *mut Transport) -> c_uint;
        pub(super) fn disc_pcm_begin(p: *mut Packetizer) -> c_uint;
        pub(super) fn disc_pcm_feed(p: *mut Packetizer, pcm: *const u8, n: usize, emit: Option<Emit>, ctx: *mut c_void) -> c_uint;
        pub(super) fn disc_pcm_discard(p: *mut Packetizer) -> c_uint;
        pub(super) fn disc_pcm_finish(p: *mut Packetizer, emit: Option<Emit>, ctx: *mut c_void) -> c_uint;
        pub(super) fn disc_rtp_audio_pack(p: *const u8, n: usize, frames: usize, seq: u16, timestamp: u32, ssrc: u32, marker: c_int, out: *mut u8, capacity: usize) -> usize;
    }
}

mod control {
    include!("control.rs");
    // Startup-only readiness. Uses the retained request builder, C parser and
    // bounded exchange; never opens ANNOUNCE/SETUP/RECORD or a media session.
    pub(super) fn receiver_ready_connect<F: FnMut() -> Result<(), Error>>(
        destination: SocketAddr, cancel: &AtomicBool, end: Instant, stop: Option<&dyn Fn() -> bool>, mut reacquire: F,
    ) -> Result<TcpStream, Error> {
        let mut readiness = Budget::until(end, cancel);
        readiness.stop = stop;
        let mut submitted = false;
        loop {
            readiness.check()?;
            let result = TcpStream::connect_timeout(&destination, readiness.slice()?);
            readiness.check()?;
            match result {
                Ok(stream) => return Ok(stream),
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                    // Only connection refusal, before any RTSP request, permits
                    // one mode10 submission. No reactivation after connect.
                    if !submitted {
                        reacquire()?;
                        submitted = true;
                        readiness.check()?;
                    }
                    std::thread::sleep(readiness.slice()?);
                }
                Err(_) => return Err(Error::Io),
            }
        }
    }
    pub(super) fn sender_receiver_options<F: FnMut() -> Result<(), Error>>(
        port: u16, cancel: &AtomicBool, end: Instant, stop: Option<&dyn Fn() -> bool>, reacquire: F,
    ) -> Result<(), Error> {
        let destination = SocketAddr::V4(SocketAddrV4::new(LOOPBACK, port));
        let stream = receiver_ready_connect(destination, cancel, end, stop, reacquire)?;
        // Readiness can overlap the stock receiver's previous teardown.
        // One shared budget, including the reconnect. No media, mode change
        // or partial/invalid reply is ever retried.
        let mut budget = Budget::until(end.min(Instant::now() + crate::ACTIVATION_CAP), cancel);
        budget.stop = stop;
        let mut saw_reply = false;
        match readiness_options(stream, destination, &mut budget, &mut saw_reply) {
            Err(Error::Eof | Error::Io) if !saw_reply => {
                std::thread::sleep(budget.slice()?);
                let second = TcpStream::connect_timeout(&destination, budget.slice()?);
                budget.check()?;
                readiness_options(second.map_err(|_| Error::Io)?, destination, &mut budget, &mut saw_reply)
            }
            result => result,
        }
    }
    fn readiness_options(stream: TcpStream, destination: SocketAddr, budget: &mut Budget<'_>,
                         saw_reply: &mut bool) -> Result<(), Error> {
        budget.check()?;
        if stream.peer_addr().map_err(|_| Error::Io)? != destination {
            return Err(Error::Destination);
        }
        match stream.local_addr().map_err(|_| Error::Io)? {
            SocketAddr::V4(address) if *address.ip() == LOOPBACK && address.port() != 0 => (),
            _ => return Err(Error::Destination),
        }
        stream.set_nodelay(true).map_err(|_| Error::Io)?;
        let mut session = ControlSession {
            tcp: Some(stream), control: None, timing: None, state: State::Opening,
            cseq: 0, generation: 0, sid: 0, session: None, endpoints: None,
            cancel: Arc::new(AtomicBool::new(false)), options: None,
            #[cfg(test)] write_chunk: usize::MAX,
        };
        let reply = session.exchange_observed(Method::Options, &[], &[], budget, saw_reply)?;
        if session.cseq != 1 || reply.frame.body_length != 0 {
            return Err(Error::Framing);
        }
        budget.check()
    }
    #[cfg(test)]
    pub(crate) fn synthetic_idle() -> (ControlSession,TcpStream,UdpSocket) {
        let listener=std::net::TcpListener::bind((LOOPBACK,0)).unwrap();
        let tcp=TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (peer,_)=listener.accept().unwrap();
        let server=UdpSocket::bind((LOOPBACK,0)).unwrap();
        let control=UdpSocket::bind((LOOPBACK,0)).unwrap();
        let timing=UdpSocket::bind((LOOPBACK,0)).unwrap();
        let endpoint=|s:&UdpSocket|LoopbackEndpoint{port:s.local_addr().unwrap().port()};
        let endpoints=Endpoints{server:endpoint(&server),control:endpoint(&server),timing:endpoint(&server),local_control:endpoint(&control),local_timing:endpoint(&timing)};
        let session=ControlSession{tcp:Some(tcp),control:Some(control),timing:Some(timing),state:State::PeerRecordAcknowledged,
            cseq:5,generation:1,sid:0,session:None,endpoints:Some(endpoints),cancel:Arc::new(AtomicBool::new(false)),options:None,write_chunk:usize::MAX};
        session.sender_arm().ok().unwrap();(session,peer,server)
    }
    #[cfg(test)]
    impl ControlSession {
        pub(crate) fn synthetic_timing_fd(&self)->i32 {self.timing.as_ref().unwrap().as_raw_fd()}
    }
    #[cfg(test)]
    #[test]
    fn unsolicited_peek_preserves_descriptor_flags() {
        let (session,_peer,_udp)=synthetic_idle();
        let fd=session.tcp.as_ref().unwrap().as_raw_fd();
        let before=unsafe{libc::fcntl(fd,libc::F_GETFL)};
        session.no_unsolicited(&mut Budget::new(&session.cancel)).unwrap();
        assert_eq!(unsafe{libc::fcntl(fd,libc::F_GETFL)},before);
    }
    // Narrow accessors inside the original module; no fixture_open path.
    impl ControlSession {
        pub(crate) fn sender_open_until(material: &Session, epoch: Epoch,
            cancel: Arc<AtomicBool>, end: Instant, first: Instant, stop: &dyn Fn() -> bool, trace: &mut StartupTrace) -> Result<Self, Error> {
            // Startup-only deadline and real process signal cancellation; endpoint checks unchanged.
            Self::open_at_startup(SocketAddrV4::new(LOOPBACK, 5000), material, epoch,
                cancel, end, first, stop, trace)
        }
        pub(crate) fn sender_arm(&self) -> Result<(), crate::Fault> {
            if self.state != State::PeerRecordAcknowledged || self.cseq != 5 {
                return Err(crate::Fault::Correlation);
            }
            self.timing.as_ref().ok_or(crate::Fault::Control)?.set_nonblocking(true).map_err(|_| crate::Fault::Io)?;
            self.control.as_ref().ok_or(crate::Fault::Control)?
                .set_nonblocking(true).map_err(|_| crate::Fault::Io)
        }
        pub(crate) fn sender_keepalive(&mut self, end: Instant, timing: &mut Option<crate::PacketTiming>)
            -> Result<(),crate::Fault> {
            let started = Instant::now();
            self.begin_options(started, end).map_err(|error| {
                if let Some(t) = timing { t.keepalive(started.elapsed(), Some(error)); }
                Self::options_fault(error)
            })
        }
        fn options_fault(error: Error) -> crate::Fault {
            match error {
                Error::Cancelled => crate::Fault::Cancelled,
                _ => crate::Fault::Control,
            }
        }
        // No new RTSP request until this reply has been checked. DATA alone
        // can proceed concurrently, with the same absolute OPTIONS deadline.
        pub(crate) fn sender_options(&mut self, end: Instant, wait: bool, timing: &mut Option<crate::PacketTiming>)
            -> Result<(),crate::Fault> {
            let Some(started) = self.options.as_ref().map(|p| p.started) else { return Ok(()) };
            let result = self.progress_options(end, wait);
            if let Some(t) = timing {
                if result != Ok(false) { t.keepalive(started.elapsed(), result.err()); }
            }
            result.map(|_| ()).map_err(Self::options_fault)?;
            // STOP padding and FLUSH must not get ahead of a queued resend
            // refusal that arrived during the blocking TCP read.
            if wait { self.sender_poll_control(timing)?; }
            Ok(())
        }
        pub(crate) fn sender_poll_control(&mut self, timing: &mut Option<crate::PacketTiming>) -> Result<(), crate::Fault> {
            let mut fds = self.sender_fds()?;
            let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, 0) };
            if n < 0 { return Err(crate::Fault::Io); }
            if n == 0 && self.options.is_none() { return Ok(()); }
            self.sender_ready(&fds, timing)
        }
        fn sender_fds(&self) -> Result<[libc::pollfd;3], crate::Fault> {
            let fd = |n| libc::pollfd {fd:n,events:libc::POLLIN,revents:0};
            Ok([fd(self.tcp.as_ref().ok_or(crate::Fault::Control)?.as_raw_fd()),
                fd(self.control.as_ref().ok_or(crate::Fault::Control)?.as_raw_fd()),
                fd(self.timing.as_ref().ok_or(crate::Fault::Control)?.as_raw_fd())])
        }
        fn sender_ready(&mut self, fds:&[libc::pollfd], timing: &mut Option<crate::PacketTiming>) -> Result<(),crate::Fault> {
            if let Some(p) = self.options.as_ref() {
                if fds[0].revents != 0 || Instant::now() >= p.end {
                    self.sender_options(p.end, false, timing)?;
                }
            } else if fds[0].revents != 0 {
                // UDP alone cannot detect a receiver that has closed RTSP.
                let mut budget = Budget::new(&self.cancel);
                budget.stop = Some(&|| crate::CANCEL.load(Ordering::Acquire));
                self.no_unsolicited(&mut budget).map_err(|error| match error {
                    Error::Cancelled => crate::Fault::Cancelled,
                    Error::Deadline | Error::StepLimit => crate::Fault::Deadline,
                    Error::Io => crate::Fault::Io,
                    _ => crate::Fault::Control,
                })?;
            }
            // Timing is not used by this fixed-clock sender. Drain bounded datagrams
            // rather than leaving an unread socket full for the lifetime of a track.
            if fds[2].revents != 0 {
                let mut bytes=[0u8;2048];
                for _ in 0..8 {
                    match self.timing.as_ref().ok_or(crate::Fault::Control)?.recv_from(&mut bytes) {
                        Ok(_) => {},
                        Err(e) if e.kind()==io::ErrorKind::WouldBlock => break,
                        Err(_) => return Err(crate::Fault::Io),
                    }
                }
            }
            if fds[1].revents == 0 {return Ok(());}
            let endpoint = self.endpoints().map_err(|_| crate::Fault::Control)?.control.address();
            let socket = self.control.as_ref().ok_or(crate::Fault::Control)?;
            let mut bytes = [0u8; 9]; // Detect oversized requests; retain none.
            match socket.recv_from(&mut bytes) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
                Err(_) => Err(crate::Fault::Io),
                Ok((n, from)) => {
                    if from != SocketAddr::V4(endpoint) {
                        return Err(crate::Fault::ControlPeer);
                    }
                    if n == 8 && bytes[0..2] == [0x80, 0xd5]
                        && bytes[2..4] == bytes[4..6]
                        && u16::from_be_bytes([bytes[6], bytes[7]]) != 0 {
                        // First validated resend request is a scoped refusal.
                        // There is no retransmit queue or silently ignored request.
                        Err(crate::Fault::ResendRequired)
                    } else {
                        Err(crate::Fault::ControlDatagram)
                    }
                }
            }
        }
        pub(crate) fn sender_wait(&mut self, fd:i32, end:Instant, cancel:&AtomicBool,
                                  timing: &mut Option<crate::PacketTiming>)->Result<bool,crate::Fault> {
            crate::admitted(end,cancel)?;
            let control=self.sender_fds()?;
            let mut fds=[control[0],control[1],control[2],
                libc::pollfd{fd,events:libc::POLLIN,revents:0},
                libc::pollfd{fd:crate::dacp::wake::signal_fd(),events:libc::POLLIN,revents:0}];
            let until = self.options.as_ref().map_or(end, |p| p.end.min(end));
            let ms=until.saturating_duration_since(Instant::now()).as_millis().max(1).min(i32::MAX as u128)as i32;
            let n=unsafe{libc::poll(fds.as_mut_ptr(),fds.len()as _,ms)};
            crate::admitted(end,cancel)?;
            if n<0 {return if io::Error::last_os_error().kind()==io::ErrorKind::Interrupted {Ok(false)}else{Err(crate::Fault::Io)};}
            self.sender_ready(&fds[..3], timing)?;
            if fds[3].revents & (libc::POLLERR|libc::POLLHUP|libc::POLLNVAL)!=0 && fds[3].revents & libc::POLLIN==0 {return Err(crate::Fault::Io);}
            Ok(fds[3].revents & libc::POLLIN !=0)
        }
        pub(crate) fn sender_datagram(&mut self, bytes: &[u8], timing: &mut Option<crate::PacketTiming>) -> Result<(), crate::Fault> {
            // The DATA budget can outlive an OPTIONS already in flight.
            if let Some(p) = self.options.as_ref() {
                if Instant::now() >= p.end { self.sender_options(p.end, false, timing)?; }
            }
            let endpoint = self.endpoints().map_err(|_| crate::Fault::Control)?.server.address();
            let socket = self.control.as_ref().ok_or(crate::Fault::Control)?;
            match socket.send_to(bytes, endpoint) {
                Ok(n) if n == bytes.len() => Ok(()),
                _ => Err(crate::Fault::Datagram), // Exactly one submission, no retry.
            }
        }
        pub(crate) fn sender_cseq(&self) -> u32 { self.cseq }
    }
}


use std::{
    ffi::{CString, c_int, c_void}, fs::File, io,
    os::{fd::{AsRawFd, FromRawFd}, unix::{ffi::OsStrExt, net::{UnixListener, UnixStream}}},
    panic::{catch_unwind, AssertUnwindSafe}, path::{Component, Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant},
};
use airplay_crypto::{ReceiverKey, ReceiverKeyEncoding, Session};
use dscp_wire::{START, DATA, FLUSH, STOP};

const FRAMES: usize = 352;
const ALAC_PCM_BYTES: usize = 1408;
const IO_CAP: Duration = Duration::from_millis(750);
const IDLE_CAP: Duration = Duration::from_secs(10);
const ACTIVATION_CAP: Duration = Duration::from_millis(1500);
const MODE10: &[u8; 13] = b"0657000C000A\0";
const STEPS: usize = 131_072;
// OPTIONS to the stock receiver during playback; it rearms its 15 s RTSP timeout and stops a zero-timeout poll (#28)
const KEEPALIVE_EVERY: Duration = Duration::from_secs(5);
const FIXTURE_SEQ: u16 = 1000;
const FIXTURE_TIMESTAMP: u32 = 0x1000_0000;
const FIXTURE_SSRC: u32 = 0x4453_4350;
const PUBLIC_DER_SHA: [u8; 32] = [
    0xe1,0x4b,0xc3,0xd4,0x79,0x3c,0xa6,0xf8,0xbe,0x15,0x6f,0xc0,0x7c,0x4d,0x41,0xef,
    0x22,0xfa,0xa0,0x82,0xfb,0x88,0x30,0x8f,0x3d,0x84,0x26,0xda,0xa5,0xa3,0x9e,0xde,
];
static CANCEL: AtomicBool = AtomicBool::new(false);
#[derive(Clone, Copy)]
pub(crate) enum Fault {
    Input, PublicKey, Entropy, Crypto, Io, Deadline, Cancelled, Dscp,
    Control, Correlation, ControlPeer, ControlDatagram, ResendRequired,
    Packetizer, Datagram, Bounds, Helper, Ownership, StreamIdle,
}
type Result<T> = std::result::Result<T, Fault>;
impl Fault {
    fn code(self) -> u8 {
        match self {
            Self::Input=>1, Self::PublicKey=>2, Self::Entropy=>3, Self::Crypto=>4,
            Self::Io=>5, Self::Deadline|Self::StreamIdle=>6, Self::Cancelled=>7, Self::Dscp=>8,
            Self::Control=>9, Self::Correlation=>10, Self::ControlPeer=>11,
            Self::ControlDatagram=>12, Self::ResendRequired=>13, Self::Packetizer=>14,
            Self::Datagram=>15, Self::Bounds=>16, Self::Helper=>17, Self::Ownership=>18,
        }
    }
}
fn error(kind: io::ErrorKind) -> io::Error { io::Error::from(kind) }
extern "C" fn cancelled(_: c_int) { CANCEL.store(true, Ordering::Relaxed); dacp::wake::signal(); }
fn install_signals() -> Result<()> {
    dacp::wake::init().map_err(|_|Fault::Io)?;
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = cancelled as libc::sighandler_t;
    if unsafe { libc::sigemptyset(&mut action.sa_mask) } != 0 { return Err(Fault::Io); }
    for signal in [libc::SIGTERM, libc::SIGINT] {
        if unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) } != 0 {
            return Err(Fault::Io);
        }
    }
    Ok(())
}
fn admitted(end: Instant, cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) { return Err(Fault::Cancelled); }
    if Instant::now() >= end { return Err(Fault::Deadline); }
    Ok(())
}
fn poll_fd(fd: i32, events: i16, end: Instant, cancel: &AtomicBool) -> Result<bool> {
    admitted(end, cancel)?;
    let ms = end.saturating_duration_since(Instant::now()).as_millis().min(i32::MAX as u128).max(1) as i32;
    let mut fds = [libc::pollfd { fd, events, revents: 0 },
        libc::pollfd { fd: if std::ptr::eq(cancel,&CANCEL) {dacp::wake::signal_fd()}else{-1}, events: libc::POLLIN, revents: 0 }];
    let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
    let p = fds[0];
    admitted(end, cancel)?;
    if n < 0 { return if io::Error::last_os_error().kind()==io::ErrorKind::Interrupted {Ok(false)}else{Err(Fault::Io)}; }
    if n == 0 { return Ok(false); }
    if p.revents & events != 0 { return Ok(true); }
    if p.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 { return Err(Fault::Io); }
    Ok(false)
}
fn pipe_input(mut bytes: &mut [u8], end: Instant, cancel: &AtomicBool) -> Result<()> {
    for _ in 0..STEPS {
        if bytes.is_empty() { return Ok(()); }
        if !poll_fd(0, libc::POLLIN, end, cancel)? { continue; }
        let n = unsafe { libc::read(0, bytes.as_mut_ptr().cast(), bytes.len()) };
        if n <= 0 { return Err(Fault::Input); }
        bytes = &mut bytes[n as usize..];
    }
    Err(Fault::Bounds)
}
fn pipe_output(mut bytes: &[u8], end: Instant, cancel: &AtomicBool) -> Result<()> {
    for _ in 0..STEPS {
        if bytes.is_empty() { return Ok(()); }
        if !poll_fd(1, libc::POLLOUT, end, cancel)? { continue; }
        let n = unsafe { libc::write(1, bytes.as_ptr().cast(), bytes.len()) };
        if n <= 0 { return Err(Fault::Io); }
        bytes = &bytes[n as usize..];
    }
    Err(Fault::Bounds)
}
fn private_pipes() -> Result<()> {
    for fd in [0, 1] {
        let mut s: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut s) } != 0 || s.st_mode & libc::S_IFMT != libc::S_IFIFO {
            return Err(Fault::Input);
        }
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(Fault::Io);
        }
    }
    Ok(())
}
struct PlayerQueue(libc::mqd_t);
impl PlayerQueue {
    fn close(mut self) -> Result<()> {
        let queue = self.0; self.0 = -1;
        if unsafe { libc::mq_close(queue) } != 0 { return Err(Fault::Io); }
        Ok(())
    }
}
impl Drop for PlayerQueue {
    fn drop(&mut self) {
        if self.0 >= 0 { let _ = unsafe { libc::mq_close(self.0) }; }
    }
}
fn activation_queue_values(owner: libc::uid_t, flags: libc::c_int,
    maximum: libc::c_long, size: libc::c_long) -> bool {
    owner == unsafe { libc::geteuid() } && flags >= 0 && flags & libc::O_NONBLOCK != 0
        && flags & libc::O_ACCMODE == libc::O_WRONLY && maximum == 32 && size == 8192
}
fn send_mode10(end: Instant, stop: &dyn Fn() -> bool) -> Result<()> {
    let queue = loop {
        admitted(end, &CANCEL)?;
        if stop() { return Err(Fault::Cancelled); }
        // No O_CREAT, mq_receive or mq_unlink. The stock owner must exist.
        let descriptor = unsafe { libc::mq_open(c"/player".as_ptr(),
            libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if descriptor >= 0 { break PlayerQueue(descriptor); }
        let error = io::Error::last_os_error();
        admitted(end, &CANCEL)?;
        if error.raw_os_error() != Some(libc::ENOENT) {
            return Err(Fault::Control);
        }
        std::thread::sleep(end.saturating_duration_since(Instant::now()).min(Duration::from_millis(25)));
    };
    let operation = (|| {
        admitted(end, &CANCEL)?;
        let before = stat_fd(queue.0).map_err(|_| Fault::Io)?;
        let mut attributes: libc::mq_attr = unsafe { std::mem::zeroed() };
        // F_GETFL translates descriptor flags to the target ABI under user-QEMU;
        // mq_getattr is retained for queue geometry, not descriptor access flags.
        let flags = unsafe { libc::fcntl(queue.0, libc::F_GETFL) };
        if unsafe { libc::mq_getattr(queue.0, &mut attributes) } != 0
            || before.st_mode & libc::S_IFMT != libc::S_IFREG || before.st_nlink != 1
            || !activation_queue_values(before.st_uid, flags,
                attributes.mq_maxmsg, attributes.mq_msgsize) {
            return Err(Fault::Ownership);
        }
        admitted(end, &CANCEL)?;
        if stop() { return Err(Fault::Cancelled); }
        // Exactly one nonblocking submission. In particular EAGAIN is fatal;
        // a full queue never causes duplicate activation or a readiness claim.
        if unsafe { libc::mq_send(queue.0, MODE10.as_ptr().cast(), MODE10.len(), 0) } != 0 {
            return Err(Fault::Control);
        }
        admitted(end, &CANCEL)?;
        let after = stat_fd(queue.0).map_err(|_| Fault::Io)?;
        if !identity(&before, &after) || after.st_nlink != 1 { return Err(Fault::Ownership); }
        Ok(())
    })();
    let closed = queue.close();
    operation?; closed
}
fn activate_stock(start: &mut control::StartupTrace) -> Result<()> {
    activate_stock_with(5000, start, |end| send_mode10(end, &|| false))
}
fn activate_stock_with(port: u16, start: &mut control::StartupTrace, activate: impl FnMut(Instant) -> Result<()>) -> Result<()> {
    // A replacement can start with a live receiver. Switching modes here
    // could reset that listener between the readiness check and START.
    let first = Instant::now();
    wait_for_stock(port, first, first + ACTIVATION_CAP, &|| false, start, activate)
}
fn reacquire_stock(first: Instant, end: Instant, stop: &dyn Fn() -> bool, start: &mut control::StartupTrace) -> Result<()> {
    wait_for_stock(5000, first, end, stop, start, |deadline| send_mode10(deadline, stop))
}
fn wait_for_stock(port: u16, first: Instant, end: Instant, stop: &dyn Fn() -> bool,
                  start: &mut control::StartupTrace, mut activate: impl FnMut(Instant) -> Result<()>) -> Result<()> {
    start.phase = 7; // Receiver readiness before the one media handshake.
    let mut activation_fault = None;
    let result = control::sender_receiver_options(port, &CANCEL, end, Some(stop), || {
        activate(end).map_err(|fault| {
            activation_fault = Some(fault);
            match fault {
                Fault::Cancelled => control::Error::Cancelled,
                Fault::Deadline => control::Error::Deadline,
                _ => control::Error::Io,
            }
        })
    });
    start.elapsed_ms = first.elapsed().as_millis().min(u64::MAX as u128) as u64;
    result.map_err(|error| {
        start.error = control::startup_error_code(error);
        activation_fault.unwrap_or(match error {
            control::Error::Cancelled => Fault::Cancelled,
            control::Error::Deadline => Fault::Deadline,
            _ => Fault::Control,
        })
    })
}
fn sextet(b: u8) -> Result<u8> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'), b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52), b'+' => Ok(62), b'/' => Ok(63),
        _ => Err(Fault::PublicKey),
    }
}
fn public_key(pem: &[u8]) -> Result<ReceiverKey> {
    // Fixed SPKI armor, no private armor/NUL/extra object; DER stays in RAM.
    let body = pem.strip_prefix(b"-----BEGIN PUBLIC KEY-----\n")
        .and_then(|p| p.strip_suffix(b"\n-----END PUBLIC KEY-----\n"))
        .ok_or(Fault::PublicKey)?;
    let mut encoded = [0u8; 392];
    let mut n = 0usize;
    for &b in body {
        if b == b'\n' { continue; }
        sextet(b)?;
        if n >= encoded.len() { return Err(Fault::PublicKey); }
        encoded[n] = b; n += 1;
    }
    if n != encoded.len() { return Err(Fault::PublicKey); }
    let mut der = [0u8; 294];
    for (i, q) in encoded.chunks_exact(4).enumerate() {
        let a = sextet(q[0])?; let b = sextet(q[1])?; let c = sextet(q[2])?; let d = sextet(q[3])?;
        der[3*i] = (a << 2) | (b >> 4);
        der[3*i+1] = (b << 4) | (c >> 2);
        der[3*i+2] = (c << 6) | d;
    }
    if openssl::sha::sha256(&der) != PUBLIC_DER_SHA { return Err(Fault::PublicKey); }
    ReceiverKey::from_pem(pem, ReceiverKeyEncoding::Spki).map_err(|_| Fault::PublicKey)
}
fn entropy() -> Result<()> {
    let mut witness = [0u8; 32];
    let n = unsafe { libc::getrandom(witness.as_mut_ptr().cast(), witness.len(), 0) };
    // Neither bytes nor raw error detail are exposed. No retry or synthetic bool.
    for byte in &mut witness { unsafe { std::ptr::write_volatile(byte, 0) }; }
    if n != 32 { return Err(Fault::Entropy); }
    Ok(())
}
fn stat_fd(fd: i32) -> io::Result<libc::stat> {
    let mut s = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut s) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(s)
}
fn private_parent(path: &Path) -> io::Result<(File, CString, libc::stat)> {
    if !path.is_absolute() {
        return Err(error(io::ErrorKind::InvalidInput));
    }
    let mut components = path.components().peekable();
    if components.next() != Some(Component::RootDir) {
        return Err(error(io::ErrorKind::InvalidInput));
    }
    let root = CString::new("/").unwrap();
    let fd = unsafe {
        libc::open(
            root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut directory = unsafe { File::from_raw_fd(fd) };
    loop {
        let Some(Component::Normal(name)) = components.next() else {
            return Err(error(io::ErrorKind::InvalidInput));
        };
        let name = CString::new(name.as_bytes()).map_err(|_| error(io::ErrorKind::InvalidInput))?;
        if components.peek().is_none() {
            let s = stat_fd(directory.as_raw_fd())?;
            if s.st_uid != unsafe { libc::geteuid() } || s.st_mode & 0o7777 != 0o700 {
                return Err(error(io::ErrorKind::PermissionDenied));
            }
            return Ok((directory, name, s));
        }
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        directory = unsafe { File::from_raw_fd(fd) };
    }
}
fn socket_stat(directory: &File, name: &CString) -> io::Result<libc::stat> {
    let mut s: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            directory.as_raw_fd(),
            name.as_ptr(),
            &mut s,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if s.st_mode & libc::S_IFMT != libc::S_IFSOCK
        || s.st_uid != unsafe { libc::geteuid() }
        || s.st_mode & 0o7777 != 0o600
    {
        return Err(error(io::ErrorKind::PermissionDenied));
    }
    Ok(s)
}
fn identity(a: &libc::stat, b: &libc::stat) -> bool {
    a.st_dev == b.st_dev && a.st_ino == b.st_ino && a.st_uid == b.st_uid && a.st_mode == b.st_mode
}

struct Config {
    peer_pid: libc::pid_t, peer_uid: libc::uid_t, generation: u64,
    listen: Duration, auth: Duration, path: PathBuf, pem: Vec<u8>,
}
fn config() -> Result<Config> {
    let end = Instant::now() + Duration::from_secs(3);
    let mut h = [0u8; 40];
    pipe_input(&mut h, end, &CANCEL)?;
    if h[..4] != *b"DABR" || h[4] != 1 || h[5..8] != [0;3] || h[38..40] != [0;2] {
        return Err(Fault::Input);
    }
    let u32_at = |at: usize| -> Result<u32> {
        Ok(u32::from_be_bytes(h[at..at+4].try_into().map_err(|_| Fault::Input)?))
    };
    let pid = u32_at(8)?; let uid = u32_at(12)?;
    let generation = u64::from_be_bytes(h[16..24].try_into().map_err(|_| Fault::Input)?);
    let listen_ms = u32_at(24)?; let auth_ms = u32_at(28)?;
    let key_len = u32_at(32)? as usize;
    let path_len = u16::from_be_bytes(h[36..38].try_into().map_err(|_| Fault::Input)?) as usize;
    if pid == 0 || pid > i32::MAX as u32 || pid as libc::pid_t == unsafe { libc::getpid() }
        || uid != unsafe { libc::geteuid() } || generation == 0
        || !(1..=600_000).contains(&listen_ms) || !(1..=30_000).contains(&auth_ms)
        || !(1..=4096).contains(&key_len) || !(1..=107).contains(&path_len) {
        return Err(Fault::Input);
    }
    let mut pem = vec![0; key_len]; let mut path = vec![0; path_len];
    pipe_input(&mut pem, end, &CANCEL)?; pipe_input(&mut path, end, &CANCEL)?;
    let name = std::str::from_utf8(&path).map_err(|_| Fault::Input)?;
    if !(name.starts_with("/emu/") || name == "/usr/data/disc-spotify/audio.sock") || name.ends_with('/')
        || name[1..].split('/').any(|part| part.is_empty() || part == "." || part == ".."
            || part.len()>64 || !part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-'|b'.'))) {
        return Err(Fault::Input);
    }
    Ok(Config { peer_pid:pid as libc::pid_t, peer_uid:uid, generation,
        listen:Duration::from_millis(u64::from(listen_ms)),
        auth:Duration::from_millis(u64::from(auth_ms)), path:PathBuf::from(name), pem })
}
// The ROOT private parent remains ROOT-owned. Only this new socket inode is ours.
struct OwnedSocket { directory: File, leaf: CString, parent: libc::stat, socket: libc::stat, path:PathBuf }
impl OwnedSocket {
    fn bind(path: &Path) -> Result<(Self, UnixListener)> {
        let (directory, leaf, parent) = private_parent(path).map_err(|_|Fault::Ownership)?;
        if leaf.as_bytes().len()>64 { return Err(Fault::Ownership); }
        let pinned = format!("/proc/self/fd/{}/{}", directory.as_raw_fd(),
            leaf.to_str().map_err(|_|Fault::Ownership)?);
        // bind is exclusive: an existing leaf fails and is never removed.
        let listener = UnixListener::bind(&pinned).map_err(|_|Fault::Ownership)?;
        let mut before: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(directory.as_raw_fd(),leaf.as_ptr(),&mut before,libc::AT_SYMLINK_NOFOLLOW) } != 0
            || before.st_mode & libc::S_IFMT != libc::S_IFSOCK
            || before.st_uid != unsafe { libc::geteuid() } || before.st_nlink != 1 {
            return Err(Fault::Ownership);
        }
        let mut owner = Self { directory, leaf, parent, socket:before, path:path.to_path_buf() };
        let prepared = (|| {
            if unsafe { libc::fchmodat(owner.directory.as_raw_fd(),owner.leaf.as_ptr(),0o600,0) } != 0 {
                return Err(Fault::Ownership);
            }
            let current = socket_stat(&owner.directory,&owner.leaf).map_err(|_|Fault::Ownership)?;
            if current.st_dev!=before.st_dev || current.st_ino!=before.st_ino || current.st_nlink!=1 {
                return Err(Fault::Ownership);
            }
            owner.socket=current;
            listener.set_nonblocking(true).map_err(|_|Fault::Io)
        })();
        if let Err(e)=prepared { drop(listener); let _=owner.cleanup(); return Err(e); }
        Ok((owner,listener))
    }
    fn current(&self) -> Result<()> {
        let parent=stat_fd(self.directory.as_raw_fd()).map_err(|_|Fault::Ownership)?;
        let (_,leaf,named_parent)=private_parent(&self.path).map_err(|_|Fault::Ownership)?;
        if leaf!=self.leaf || !identity(&named_parent,&self.parent) {return Err(Fault::Ownership);}
        let mut node:libc::stat=unsafe{std::mem::zeroed()};
        if !identity(&parent,&self.parent)
            || unsafe{libc::fstatat(self.directory.as_raw_fd(),self.leaf.as_ptr(),&mut node,libc::AT_SYMLINK_NOFOLLOW)}!=0
            || !identity(&node,&self.socket) || node.st_nlink!=1 {
            return Err(Fault::Ownership);
        }
        Ok(())
    }
    fn cleanup(self) -> Result<()> {
        self.current()?;
        if unsafe{libc::unlinkat(self.directory.as_raw_fd(),self.leaf.as_ptr(),0)}!=0 {
            return Err(Fault::Ownership);
        }
        Ok(())
    }
}
#[derive(Clone, Default)]
struct PacketTiming {
    last: Option<Instant>,
    span: Duration,
    summary: helper_timing::SenderTiming,
    after_keepalive: bool,
}

impl PacketTiming {
    fn keepalive(&mut self, elapsed: Duration, error: Option<control::Error>) {
        let s = &mut self.summary;
        s.keepalives = s.keepalives.saturating_add(1);
        s.max_keepalive_us = s.max_keepalive_us.max(elapsed.as_micros().min(u64::MAX as u128) as u64);
        s.keepalive_error = error.map(control::startup_error_code).unwrap_or(0);
        self.after_keepalive = error.is_none() && self.last.is_some();
    }

    fn record(&mut self, now: Instant, padded_stop: bool) {
        let s = &mut self.summary;
        s.packets = s.packets.saturating_add(1);
        if let Some(last) = self.last.replace(now) {
            let gap = now.saturating_duration_since(last);
            self.span = self.span.saturating_add(gap);
            s.span_us = self.span.as_micros().min(u64::MAX as u128) as u64;
            let gap_us = gap.as_micros().min(u64::MAX as u128) as u64;
            if std::mem::take(&mut self.after_keepalive) {
                s.max_after_keepalive_us = s.max_after_keepalive_us.max(gap_us);
            }
            if s.max_gap_packet == 0 || gap_us > s.max_gap_us {
                s.max_gap_packet = s.packets;
                s.max_gap_us = gap_us;
            }
            if padded_stop { s.padded_stop_gap_us = gap_us; }
            s.under_1_ms += u64::from(gap < Duration::from_millis(1));
            s.over_30_ms += u64::from(gap > Duration::from_millis(30));
            s.over_100_ms += u64::from(gap > Duration::from_millis(100));
        }
    }
}

#[derive(Clone, Default)]
struct Accounting {
    input:u64, wire:u64, padding:u64, flushed:u64, aborted:u64,
    packets:u64, requests:u64, data_acks:u64, flush_acks:u64, stop_acks:u64,
    begun:bool, active:bool,
    timing: Option<PacketTiming>,
}
impl Accounting {
    fn reset_timing(&mut self) {
        if let Some(timing) = &mut self.timing {
            *timing = PacketTiming::default();
        }
    }

    fn append_timing(&self, line: &mut String, state: PublicState) {
        if !matches!(state, PublicState::Flushed | PublicState::Stopped | PublicState::Failed) { return; }
        let Some(timing) = &self.timing else { return };
        if timing.summary.packets == 0 && timing.summary.keepalives == 0 { return; }
        let Ok(summary) = serde_json::to_string(&timing.summary) else { return };
        let field = format!(",\"sender\":{summary}");
        if line.len() + field.len() <= 1024 {
            if let Some(prefix) = line.strip_suffix("}\n") {
                line.insert_str(prefix.len(), &field);
            }
        }
    }

    fn begin(&mut self)->Result<()> {
        if self.begun {return Err(Fault::Dscp);}
        self.begun=true;self.active=true;Ok(())
    }
    fn pending(&self)->Result<u64> {
        let valid=self.wire.checked_sub(self.padding).ok_or(Fault::Bounds)?;
        self.input.checked_sub(valid.checked_add(self.flushed).and_then(|n|n.checked_add(self.aborted))
            .ok_or(Fault::Bounds)?).ok_or(Fault::Bounds)
    }
    fn request(&mut self)->Result<()> {
        let n=self.requests.checked_add(1).ok_or(Fault::Bounds)?;
        self.requests=n;Ok(())
    }
    fn input(&mut self,bytes:usize)->Result<()> {
        if !self.active || bytes==0 || bytes>dscp_wire::PCM_BYTES || bytes%4!=0 {return Err(Fault::Dscp);}
        let n=self.input.checked_add((bytes/4)as u64).ok_or(Fault::Bounds)?;
        self.input=n;Ok(())
    }
    fn wire_next(&self,pad:usize)->Result<Self> {
        if !self.active || pad>351 {return Err(Fault::Packetizer);}
        let mut next=self.clone();
        next.wire=self.wire.checked_add(352).ok_or(Fault::Bounds)?;
        next.padding=self.padding.checked_add(pad as u64).filter(|n|*n<=351).ok_or(Fault::Bounds)?;
        next.packets=self.packets.checked_add(1).ok_or(Fault::Bounds)?;
        next.pending()?;Ok(next)
    }
    fn flush(&mut self,carry:usize)->Result<()> {
        if !self.active || carry>351 || self.pending()?!=carry as u64 {return Err(Fault::Packetizer);}
        self.flushed=self.flushed.checked_add(carry as u64).ok_or(Fault::Bounds)?;Ok(())
    }
    fn flush_ack(&mut self)->Result<()> {
        self.flush_acks=self.flush_acks.checked_add(1).ok_or(Fault::Bounds)?;Ok(())
    }
    fn abort(&mut self)->Result<()> {
        self.aborted=self.aborted.checked_add(self.pending()?).ok_or(Fault::Bounds)?;
        self.active=false;Ok(())
    }
    fn stop_ack(&mut self)->Result<()> {
        if !self.active || self.pending()?!=0 || self.stop_acks!=0 {return Err(Fault::Packetizer);}
        self.stop_acks=1;self.active=false;Ok(())
    }
}
fn pad_frames(carry:usize)->Result<usize> {
    if carry>351 {return Err(Fault::Packetizer);}
    Ok(if carry==0{0}else{352-carry})
}
// The ONLY shared candidate STOP policy. Never call finish on a short tail.
// Zero storage is separate from raw.carry and from callback/context storage.
fn pad_and_finish(raw:&mut ffi::Packetizer,emit:ffi::Emit,ctx:*mut c_void)->Result<usize> {
    if raw.state!=1 {return Err(Fault::Packetizer);}
    let pad=pad_frames(raw.frames)?;
    if pad!=0 {
        let zeros=[0u8;1404];
        if unsafe{ffi::disc_pcm_feed(raw,zeros.as_ptr(),pad*4,Some(emit),ctx)}!=1 {
            return Err(Fault::Packetizer);
        }
    }
    if raw.frames!=0 || unsafe{ffi::disc_pcm_finish(raw,Some(emit),ctx)}!=1
        || raw.frames!=0 || raw.state!=3 {return Err(Fault::Packetizer);}
    Ok(pad)
}
#[derive(Clone,Copy)]
enum PublicState { Initial=0, Listening=1, Started=2, Flushed=3, Stopped=4, Failed=5, Shutdown=6 }
fn report(state:PublicState,kind:u8,epoch:u64,completed:u64,c:&Accounting,entropy_ready:bool,peer_matched:bool,cleanup_confirmed:bool,start:&control::StartupTrace)->Result<()> {
    let valid_wire=c.wire.checked_sub(c.padding).ok_or(Fault::Bounds)?;
    let mut text=format!("{{\"state\":{},\"kind\":{},\"valid_input_frames\":{},\"valid_wire_frames\":{},\"wire_frames\":{},\"padding_frames\":{},\"flush_discard_frames\":{},\"abort_discard_frames\":{},\"wire_packets\":{},\"requests\":{},\"data_acks\":{},\"flush_acks\":{},\"stop_acks\":{},\"entropy_ready\":{},\"peer_matched\":{},\"cleanup_confirmed\":{},\"stream_epoch\":{},\"streams_completed\":{},\"capture_qualified\":false,\"native_generation_qualified\":false,\"whole_health_qualified\":false,\"start_phase\":{},\"start_error\":{},\"start_elapsed_ms\":{},\"start_completed_ms\":[{},{},{},{},{}]}}\n",
        state as u8,kind,c.input,valid_wire,c.wire,c.padding,c.flushed,c.aborted,c.packets,
        c.requests,c.data_acks,c.flush_acks,c.stop_acks,entropy_ready,peer_matched,cleanup_confirmed,epoch,completed,
        start.phase,start.error,start.elapsed_ms,start.completed_ms[0],start.completed_ms[1],start.completed_ms[2],start.completed_ms[3],start.completed_ms[4]);
    if text.len()>1024{return Err(Fault::Bounds);}
    c.append_timing(&mut text, state);
    // Failure/signal reports have their own bounded output opportunity, never
    // a fresh network/request budget; they contain only fixed fields/counters.
    let output_cancel=AtomicBool::new(false);
    pipe_output(text.as_bytes(),Instant::now()+IO_CAP,&output_cancel)
}
struct Wire {
    material:Session, control:control::ControlSession, cancel:Arc<AtomicBool>,
    end:Instant, generation:u64, seq:u16, timestamp:u32, marker:bool,
    padding_for_next:usize, counts:Accounting, fault:Option<Fault>,
}
impl Wire {
    fn send(&mut self,body:&[u8],frames:usize)->Result<()> {
        admitted(self.end,&CANCEL)?;
        if frames!=352 || body.len()!=1412 {return Err(Fault::Packetizer);}
        let next=self.counts.wire_next(self.padding_for_next)?;
        let sealed=self.material.encrypt_alac_payload(frames,body).map_err(|_|Fault::Crypto)?;
        admitted(self.end,&CANCEL)?;
        let payload=sealed.as_bytes();let mut packet=[0u8;1424];
        let n=unsafe{ffi::disc_rtp_audio_pack(payload.as_ptr(),payload.len(),frames,self.seq,
            self.timestamp,FIXTURE_SSRC,c_int::from(self.marker),packet.as_mut_ptr(),packet.len())};
        if n!=1424{return Err(Fault::Packetizer);}
        admitted(self.end,&CANCEL)?;
        self.control.sender_datagram(&packet[..n], &mut self.counts.timing)?;
        // Account actual full submission even if its post-check then refuses.
        self.counts=next;
        if let Some(timing) = &mut self.counts.timing {
            timing.record(Instant::now(), self.padding_for_next != 0);
        }
        self.padding_for_next=0;
        self.seq=self.seq.wrapping_add(1);self.timestamp=self.timestamp.wrapping_add(352);
        self.marker=false;
        admitted(self.end,&CANCEL)
    }
}
unsafe extern "C" fn emit_wire(ctx:*mut c_void,body:*const u8,n:usize,frames:usize)->c_int {
    if ctx.is_null(){return 0;}
    let wire=unsafe{&mut *ctx.cast::<Wire>()};
    if body.is_null()||n!=1412||frames!=352{wire.fault=Some(Fault::Packetizer);return 0;}
    let body=unsafe{std::slice::from_raw_parts(body,n)};
    match catch_unwind(AssertUnwindSafe(||wire.send(body,frames))) {
        Ok(Ok(()))=>1,Ok(Err(e))=>{wire.fault=Some(e);0},
        Err(_)=>{wire.fault=Some(Fault::Helper);0},
    }
}
fn request_shape(op:u8,n:usize)->Result<()> {
    match op {
        START if n==8=>Ok(()),DATA if n>0&&n<=dscp_wire::PCM_BYTES&&n%4==0=>Ok(()),
        FLUSH|STOP if n==0=>Ok(()),_=>Err(Fault::Dscp),
    }
}
type StreamControl<'a> = (&'a mut control::ControlSession, &'a mut Option<PacketTiming>);
fn request<'a>(
    stream: &UnixStream,
    idle_end: Instant,
    mut control: Option<StreamControl<'_>>,
    storage: &'a mut [u8; dscp_wire::PCM_BYTES],
) -> Result<(u8, &'a [u8], Instant, Instant)> {
    // Take the available header in one read. Even a single byte ends the idle
    // wait and starts the shared budget for the rest of the frame and its ACK.
    let mut h = [0u8; dscp_wire::HEADER];
    let got = helper_read(stream, &mut h, 1, idle_end, &mut control).map_err(|e|
        if control.is_some() && matches!(e, Fault::Deadline) { Fault::StreamIdle } else { e })?;
    let first = Instant::now();
    let end = first + IO_CAP;
    helper_read(stream, &mut h[got..], dscp_wire::HEADER - got, end, &mut control)?;
    let op = h[5];
    let n = u32::from_le_bytes(h[8..12].try_into().map_err(|_| Fault::Dscp)?) as usize;
    request_shape(op, n)?;
    if h != dscp_wire::header(op, n) { return Err(Fault::Dscp); }
    let body = storage.get_mut(..n).ok_or(Fault::Dscp)?;
    helper_read(stream, body, n, end, &mut control)?;
    admitted(end, &CANCEL)?;
    Ok((op, body, end, first))
}
fn peer_identity(stream:&UnixStream,cfg:&Config)->Result<()> {
    let mut peer:libc::ucred=unsafe{std::mem::zeroed()};
    let mut size=std::mem::size_of_val(&peer)as libc::socklen_t;
    if unsafe{libc::getsockopt(stream.as_raw_fd(),libc::SOL_SOCKET,libc::SO_PEERCRED,
        (&mut peer as *mut libc::ucred).cast(),&mut size)}!=0
        ||size as usize!=std::mem::size_of_val(&peer)
        ||peer.uid!=cfg.peer_uid||peer.pid!=cfg.peer_pid{return Err(Fault::Ownership);}
    Ok(())
}
// Idle lifetime is unlimited; each poll window and cancellation check is bounded.
// Active accepted-peer/DSCP/RTSP deadlines are separate and never renewed here.
fn accept_idle(listener:&UnixListener,owned:&OwnedSocket,window:Duration)->Result<Option<UnixStream>> {
    loop {
        if CANCEL.load(Ordering::Acquire) { return Ok(None); }
        owned.current()?;
        let end=Instant::now()+window;
        loop {
            match poll_fd(listener.as_raw_fd(),libc::POLLIN,end,&CANCEL) {
                Ok(false)=>continue,
                Ok(true)=>match listener.accept() {
                    Ok((stream,_))=>{owned.current()?;return Ok(Some(stream));},
                    Err(e) if e.kind()==io::ErrorKind::WouldBlock=>continue,
                    Err(_)=>return Err(Fault::Io),
                },
                Err(Fault::Deadline)=>break,
                Err(Fault::Cancelled)=>return Ok(None),
                Err(e)=>return Err(e),
            }
        }
    }
}
// Native cancels an in-flight START with shutdown(SHUT_RDWR). Observe
// the disconnect without consuming any queued DSCP bytes. This check
// lives only for the handshake and never runs on the PCM path.
fn start_cancelled(stream: &UnixStream) -> bool {
    if CANCEL.load(Ordering::Acquire) { return true; }
    let mut fd = libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLRDHUP, revents: 0 };
    // HUP, ERR and NVAL are reported even when not requested.
    unsafe { libc::poll(&mut fd, 1, 0) != 0 }
}

fn serve_one(stream:UnixStream,cfg:&Config,material:Session,counts:&mut Accounting,
    peer_matched:&mut bool,completed:u64,start:&mut control::StartupTrace)->Result<()> {
    peer_identity(&stream,cfg)?;*peer_matched=true;
    stream.set_nonblocking(true).map_err(|_|Fault::Io)?;
    let auth_end=Instant::now()+cfg.auth;
    // The packetizer consumes each borrowed slice before the next request.
    let mut storage = [0u8; dscp_wire::PCM_BYTES];
    let(op,body,_,first)=request(&stream,auth_end,None,&mut storage)?;
    if op!=START||body!=[0x44,0xac,0,0,2,0,1,0]{return Err(Fault::Dscp);}
    // Header/body admission stays750ms. Only validated START extends the complete
    // receiver handshake plus ACK, anchored to the original first byte; no phase reset.
    let end=first+control::STARTUP_OPERATION;
    admitted(end,&CANCEL)?;
    counts.request()?;
    let stopped = || start_cancelled(&stream);
    reacquire_stock(first,end,&stopped,start)?;
    let cancel=Arc::new(AtomicBool::new(false));
    let epoch=control::Epoch{generation:cfg.generation,seq:FIXTURE_SEQ,timestamp:FIXTURE_TIMESTAMP};
    let session=control::ControlSession::sender_open_until(&material,epoch,Arc::clone(&cancel),end,first,&stopped,start)
        .map_err(|error| if error == control::Error::Cancelled { Fault::Cancelled } else { Fault::Control })?;
    if stopped() { return Err(Fault::Cancelled); }
    admitted(end,&CANCEL)?;session.sender_arm()?;
    let mut wire=Wire{material,control:session,cancel,end,generation:cfg.generation,
        seq:FIXTURE_SEQ,timestamp:FIXTURE_TIMESTAMP,marker:true,padding_for_next:0,
        counts:counts.clone(),fault:None};
    if helper_timing::enabled() {
        wire.counts.timing = Some(PacketTiming::default());
    }
    let mut raw=Box::new(ffi::Packetizer{carry:[0;1404],frames:0,state:0});
    // Optional controls must never hold up START/PCM or change audio admission.
    // Discovery/Avahi spawn run on the worker. Declare after wire so unwinding
    // cancels/unpublishes before dropping the RTSP session as well.
    let mut dacp = dacp::Server::start(PathBuf::from("/usr/data/disc-spotify/catalog.sock"),
        cfg.peer_pid,cfg.peer_uid).ok();
    let result:Result<()>=(||{
        if unsafe{ffi::disc_pcm_begin(&mut *raw)}!=1{return Err(Fault::Packetizer);}
        wire.counts.begin()?;
        helper_ack(&stream,START,end,&CANCEL)?;
        report(PublicState::Started,0,cfg.generation,completed,&wire.counts,true,true,false,start)?;
        let mut keepalive=Instant::now();
        loop {
            let idle=Instant::now()+IDLE_CAP;
            let control = (&mut wire.control, &mut wire.counts.timing);
            let(op,body,end,_)=request(&stream,idle,Some(control),&mut storage)?;
            wire.end=end;wire.counts.request()?;
            if matches!(op, FLUSH | STOP) {
                wire.control.sender_options(end, true, &mut wire.counts.timing)?;
            }
            match op {
                DATA=>{
                    wire.counts.input(body.len())?;
                    let ctx:*mut Wire=&mut wire;
                    let code=unsafe{ffi::disc_pcm_feed(&mut *raw,body.as_ptr(),body.len(),Some(emit_wire),ctx.cast())};
                    if code!=1||raw.state!=1||raw.frames>351||wire.counts.pending()?!=raw.frames as u64 {
                        return Err(wire.fault.unwrap_or(Fault::Packetizer));
                    }
                    wire.control.sender_poll_control(&mut wire.counts.timing)?;
                    helper_ack(&stream,DATA,end,&CANCEL)?;
                    wire.counts.data_acks=wire.counts.data_acks.checked_add(1).ok_or(Fault::Bounds)?;
                    // Read the reply from the ordinary sender poll loop. A slow
                    // OPTIONS reply must not stall the next DATA (issue #28).
                    if keepalive.elapsed()>=KEEPALIVE_EVERY {
                        wire.control.sender_keepalive(end, &mut wire.counts.timing)?;
                        keepalive=Instant::now();
                    }
                }
                FLUSH=>{
                    if raw.state!=1||raw.frames>351||wire.counts.pending()?!=raw.frames as u64
                        ||wire.counts.flush_acks==u64::MAX{return Err(Fault::Packetizer);}
                    let old=raw.frames;let before=wire.control.sender_cseq();
                    let epoch=control::Epoch{generation:wire.generation,seq:wire.seq,timestamp:wire.timestamp};
                    wire.control.flush_until(epoch,end).map_err(|_|Fault::Control)?;
                    if wire.control.sender_cseq()!=before.checked_add(1).ok_or(Fault::Bounds)?{
                        return Err(Fault::Correlation);
                    }
                    if unsafe{ffi::disc_pcm_discard(&mut *raw)}!=1||raw.frames!=0{return Err(Fault::Packetizer);}
                    wire.counts.flush(old)?;wire.marker=true;
                    helper_ack(&stream,FLUSH,end,&CANCEL)?;
                    wire.counts.flush_ack()?;
                    report(PublicState::Flushed,0,cfg.generation,completed,&wire.counts,true,true,false,start)?;
                    wire.counts.reset_timing();
                }
                STOP=>{
                    if raw.state!=1||wire.counts.pending()?!=raw.frames as u64{return Err(Fault::Packetizer);}
                    wire.padding_for_next=pad_frames(raw.frames)?;
                    let planned=wire.padding_for_next;let before_padding=wire.counts.padding;
                    let ctx:*mut Wire=&mut wire;
                    let actual=pad_and_finish(&mut *raw,emit_wire,ctx.cast())?;
                    if actual!=planned||wire.padding_for_next!=0&&planned!=0
                        ||wire.counts.padding!=before_padding+planned as u64||wire.counts.pending()?!=0{
                        return Err(Fault::Packetizer);
                    }
                    wire.control.sender_poll_control(&mut wire.counts.timing)?;
                    let before=wire.control.sender_cseq();
                    drop(dacp.take()); // Withdraw before RTSP leaves RECORDed state.
                    wire.control.close_until(end).map_err(|_|Fault::Control)?;
                    if wire.control.sender_cseq()!=before.checked_add(1).ok_or(Fault::Bounds)?
                        ||wire.control.state()!=control::State::Closed{return Err(Fault::Correlation);}
                    helper_ack(&stream,STOP,end,&CANCEL)?;
                    wire.counts.stop_ack()?;
                    return Ok(());
                }
                _=>return Err(Fault::Dscp),
            }
        }
    })();
    disconnect_client(stream, dacp);
    if result.is_err(){
        wire.cancel.store(true,Ordering::Release);
        wire.control.shutdown_local();
        // Abort accounting is distinct from explicit FLUSH discard. C may have
        // cleared carry after a failed emit; arithmetic includes unsent input.
        let aborted=wire.counts.abort();
        if raw.state==1{let _=unsafe{ffi::disc_pcm_discard(&mut *raw)};}
        *counts=wire.counts;
        if aborted.is_err(){return Err(Fault::Bounds);}
        return result;
    }
    *counts=wire.counts;Ok(())
}
// No further DATA can be handled here. Close the input before joining
// the optional publisher, which can take longer than a PCM block. A
// write accepted during that join would have no possible ACK.
fn disconnect_client<P>(stream: UnixStream, publisher: Option<P>) {
    drop(stream);
    drop(publisher);
}

// A transient error means poll again within the same budget. An actual
// zero-byte transfer means the peer is gone and must never be retried.
fn socket_progress(n: isize, end: Instant, cancel: &AtomicBool) -> Result<usize> {
    if n < 0 {
        let kind = io::Error::last_os_error().kind();
        admitted(end, cancel)?;
        return match kind {
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => Ok(0),
            _ => Err(Fault::Dscp),
        };
    }
    admitted(end, cancel)?;
    if n == 0 { return Err(Fault::Dscp); }
    Ok(n as usize)
}

fn helper_read(stream: &UnixStream, bytes: &mut [u8], minimum: usize, end: Instant,
    control: &mut Option<StreamControl<'_>>) -> Result<usize> {
    let mut got = 0;
    for _ in 0..STEPS {
        if got >= minimum { return Ok(got); }
        let fd = stream.as_raw_fd();
        let ready = if let Some((c, timing)) = control { c.sender_wait(fd, end, &CANCEL, timing)? }
            else { poll_fd(fd, libc::POLLIN, end, &CANCEL)? };
        if !ready { continue; }
        let rest = &mut bytes[got..];
        let n = unsafe { libc::recv(fd, rest.as_mut_ptr().cast(), rest.len(), libc::MSG_DONTWAIT) };
        got += socket_progress(n, end, &CANCEL)?;
    }
    Err(Fault::Bounds)
}
fn helper_ack(stream: &UnixStream, op: u8, end: Instant, cancel: &AtomicBool) -> Result<()> {
    let header = dscp_wire::header(op | 0x80, 0);
    let mut bytes = &header[..];
    // The peer normally waits for this ACK. Poll only on backpressure.
    let mut blocked = false;
    for _ in 0..STEPS {
        admitted(end, cancel)?;
        if bytes.is_empty() { return Ok(()); }
        if blocked && !poll_fd(stream.as_raw_fd(), libc::POLLOUT, end, cancel)? { continue; }
        let n = unsafe { libc::send(stream.as_raw_fd(), bytes.as_ptr().cast(), bytes.len(),
            libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) };
        let sent = socket_progress(n, end, cancel)?;
        blocked = sent == 0;
        bytes = &bytes[sent..];
    }
    Err(Fault::Bounds)
}

// Idle preparation has no accepted client. Only actual cancellation can become
// normal shutdown; entropy/crypto/ownership errors remain failures even if canceled.
fn idle_prepared<T>(result:Result<T>,cancelled:bool)->Result<Option<T>> {
    match result {
        Ok(value)=>Ok(if cancelled {None}else{Some(value)}),
        Err(Fault::Cancelled) if cancelled=>Ok(None),
        Err(error)=>Err(error),
    }
}
#[derive(Default)]
struct Runtime { counts:Accounting, entropy:bool, peer:bool, cleaned:bool, epoch:u64, completed:u64, start:control::StartupTrace }
fn run(state:&mut Runtime)->Result<()> {
    private_pipes()?;install_signals()?;
    let mut cfg=config()?;
    let receiver=public_key(&cfg.pem)?;cfg.pem.fill(0);
    state.epoch=cfg.generation;
    activate_stock(&mut state.start)?; // Keep failure timing until first LISTENING.
    let(owned,listener)=OwnedSocket::bind(&cfg.path)?;
    let served=match catch_unwind(AssertUnwindSafe(||->Result<()>{
        loop {
            if CANCEL.load(Ordering::Acquire) {return Ok(());}
            state.counts=Accounting::default();state.peer=false;state.entropy=false;state.start=control::StartupTrace::default();
            // Preparation is outside the bounded START handshake; unchanged RAND/RSA
            // calls are synchronous and not preemptible. Never reuse AES material.
            entropy()?;state.entropy=true;
            if CANCEL.load(Ordering::Acquire) {return Ok(());}
            let prepared=control::prepare_after_entropy_admission(&receiver,true,&CANCEL)
                .map_err(|error|if error==control::Error::Cancelled {Fault::Cancelled}else{Fault::Crypto});
            let Some(material)=idle_prepared(prepared,CANCEL.load(Ordering::Acquire))? else {return Ok(());};
            owned.current()?;
            report(PublicState::Listening,0,state.epoch,state.completed,&state.counts,true,false,false,&state.start)?;
            let Some(stream)=accept_idle(&listener,&owned,cfg.listen)? else { return Ok(()); };
            cfg.generation=state.epoch; // Local connection correlation, not native generation.
            // Stream faults terminate this helper. Reusing stock RECORD state after
            // a stall/resend refusal has no device qualification; require retirement.
            serve_one(stream,&cfg,material,&mut state.counts,&mut state.peer,state.completed,&mut state.start)?;
            state.completed=state.completed.checked_add(1).ok_or(Fault::Bounds)?;
            owned.current()?;
            report(PublicState::Stopped,0,state.epoch,state.completed,&state.counts,true,true,false,&state.start)?;
            state.epoch=state.epoch.checked_add(1).ok_or(Fault::Bounds)?;
        }
    })){
        Ok(value)=>value,Err(_)=>Err(Fault::Helper),
    };
    drop(listener);
    let cleaned=owned.cleanup();state.cleaned=cleaned.is_ok();
    served?;cleaned?;
    report(PublicState::Shutdown,0,state.epoch,state.completed,&state.counts,state.entropy,state.peer,true,&state.start)
}
fn pure_checks()->Result<usize> {
    let mut checks=control::startup_budget_checks().map_err(|_|Fault::Bounds)?;
    checks+=dacp::pure_checks().map_err(|_|Fault::Bounds)?;
    let require=|ok:bool|->Result<()> {if ok{Ok(())}else{Err(Fault::Bounds)}};
    require(MODE10.len()==13 && MODE10==b"0657000C000A\0"
        && ACTIVATION_CAP<Duration::from_secs(5) && IO_CAP==Duration::from_millis(750))?;checks+=1;
    let uid=unsafe{libc::geteuid()};
    let write_nonblock=libc::O_WRONLY|libc::O_NONBLOCK;
    require(activation_queue_values(uid,write_nonblock,32,8192))?;checks+=1;
    require(!activation_queue_values(uid.wrapping_add(1),write_nonblock,32,8192)
        && !activation_queue_values(uid,-1,32,8192)
        && !activation_queue_values(uid,libc::O_WRONLY,32,8192)
        && !activation_queue_values(uid,libc::O_NONBLOCK|libc::O_RDONLY,32,8192)
        && !activation_queue_values(uid,libc::O_NONBLOCK|libc::O_RDWR,32,8192)
        && !activation_queue_values(uid,write_nonblock,31,8192)
        && !activation_queue_values(uid,write_nonblock,32,8191))?;checks+=1;
    require(matches!(idle_prepared(Ok(1u8),true),Ok(None)))?;checks+=1;
    require(matches!(idle_prepared(Ok(1u8),false),Ok(Some(1))))?;checks+=1;
    require(matches!(idle_prepared::<u8>(Err(Fault::Cancelled),true),Ok(None)))?;checks+=1;
    require(matches!(idle_prepared::<u8>(Err(Fault::Cancelled),false),Err(Fault::Cancelled)))?;checks+=1;
    require(matches!(idle_prepared::<u8>(Err(Fault::Crypto),true),Err(Fault::Crypto)))?;checks+=1;
    require(matches!(idle_prepared::<u8>(Err(Fault::Entropy),true),Err(Fault::Entropy)))?;checks+=1;
    for carry in 0..352 {
        let pad=pad_frames(carry)?;
        require(pad<=351 && (carry==0&&pad==0 || carry>0&&carry+pad==352))?;checks+=1;
        for cut in [1usize,351,1024] {
            let frames=704+carry;let mut c=Accounting::default();c.begin()?;
            let mut at=0usize;
            while at<frames {
                let chunk=(frames-at).min(cut);c.input(chunk*4)?;at+=chunk;
                while c.pending()?>=352 {c=c.wire_next(0)?;}
            }
            require(c.input==frames as u64&&c.wire==(frames/352*352)as u64
                &&c.pending()?==(frames%352)as u64)?;
            let tail=pad_frames(c.pending()?as usize)?;
            if tail>0{c=c.wire_next(tail)?;}
            require(c.wire==((frames+351)/352*352)as u64&&c.padding==tail as u64&&c.pending()?==0)?;
            checks+=2;
        }
    }
    let mut c=Accounting::default();
    require(c.input(4).is_err())?;checks+=1;c.begin()?;
    for bytes in [0,1,3,4097,4100] {require(c.input(bytes).is_err())?;checks+=1;}
    require(request_shape(DATA,4096).is_ok()&&request_shape(DATA,4).is_ok()
        &&request_shape(STOP,4).is_err()&&pad_frames(352).is_err())?;checks+=1;
    c.input=44_100*150;require(c.input(4).is_ok())?;checks+=1;
    c.requests=65_535;require(c.request().is_ok())?;checks+=1;
    c.input=u64::MAX;require(c.input(4096).is_err())?;checks+=1;
    let mut c=Accounting::default();c.begin()?;c.input(360*4)?;c=c.wire_next(0)?;
    require(c.pending()?==8)?;checks+=1;c.flush(8)?;require(c.pending()?==0&&c.padding==0)?;checks+=1;
    // Repeated scrubbing has no 16-seek lifetime ceiling; overflow still refuses.
    for _ in 0..32 {c.flush(0)?;c.flush_ack()?;}
    require(c.flush_acks==32&&c.pending()?==0)?;checks+=1;
    c.flush_acks=u64::MAX;require(c.flush_ack().is_err())?;checks+=1;
    c.abort()?;require(c.input(4).is_err()&&c.begin().is_err()&&c.stop_ack().is_err())?;checks+=1;
    Ok(checks)
}
#[path = "../../native/service/src/fp_mode.rs"]
mod fp_mode;

fn main(){
    fp_mode::check();
    std::panic::set_hook(Box::new(|_|{}));
    // Isolated D-Bus publisher child: no DSCP pipes, activation or PCM work.
    let args:Vec<_>=std::env::args_os().collect();
    if args.len()==3 && args[1]=="--dacp-publish" {
        let port=args[2].to_str().and_then(|s|s.parse::<u16>().ok()).filter(|p|*p!=0);
        std::process::exit(if port.is_some_and(|p|dacp::publish(p).is_ok()){0}else{1});
    }
    let mut state=Runtime::default();
    let result=catch_unwind(AssertUnwindSafe(||->Result<()>{
        let args:Vec<_>=std::env::args_os().collect();
        if args.len()==2&&args[1]=="--self-check" {
            let checks=pure_checks()?;
            let text=format!("{{\"self_check\":true,\"checks\":{},\"crypto\":false,\"network\":false,\"capture_qualified\":false}}\n",checks);
            return pipe_output(text.as_bytes(),Instant::now()+IO_CAP,&CANCEL);
        }
        if args.len()!=1{return Err(Fault::Input);}
        run(&mut state)
    }));
    if let Ok(Ok(()))=result{return;}
    let fault=match result{Ok(Err(e))=>e,_=>Fault::Helper};
    let _=report(PublicState::Failed,fault.code(),state.epoch,state.completed,&state.counts,state.entropy,state.peer,state.cleaned,&state.start);
    std::process::exit(1);
}
