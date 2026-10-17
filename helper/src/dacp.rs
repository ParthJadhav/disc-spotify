// SPDX-License-Identifier: GPL-3.0-or-later
//! Session-scoped DACP. All network/catalog/Avahi work runs off the PCM thread.
use serde::{Deserialize, de::DeserializeOwned};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::{ffi::OsStrExt, net::UnixStream, process::CommandExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(crate) const SERVICE: &str = "iTunes_Ctrl_56B29BB6CB904862";
const ACTIVE_REMOTE: &str = "1986535575";
const HTTP_MAX: usize = 2048;
const JSON_MAX: usize = 32768; // Includes LF (native v8).
const TICK: Duration = Duration::from_millis(10);
#[path = "wake.rs"]
pub(crate) mod wake;
const REQUEST_CAP: Duration = Duration::from_millis(400); // Stock HTTP receive timeout is 500 ms.
const HEADER_CAP: Duration = Duration::from_millis(100);
const PIN_CAP: Duration = Duration::from_secs(15);
const PUBLISH_CAP: Duration = Duration::from_secs(30);
const RETRY_MIN: Duration = Duration::from_millis(250);
const RETRY_MAX: Duration = Duration::from_secs(2);
#[path = "dacp_publish.rs"]
mod publisher;
pub(crate) use publisher::run as publish;

// Only static labels and numeric status leave this module; never log HTTP,
// catalog replies, panic payloads, account data or native error strings.
fn diagnostic(phase: &str, result: &str, code: i32) {
    let _ = writeln!(
        io::stderr().lock(),
        "{}",
        serde_json::json!({
            "event":"disc_dacp_v1", "phase":phase, "result":result, "code":code
        })
    );
}
fn guarded<T>(phase: &str, action: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(action)) {
        Ok(value) => Some(value),
        Err(_) => {
            // main's panic hook is silent. Report without exposing the payload.
            diagnostic(phase, "panic", 0);
            None
        }
    }
}

fn refused() -> io::Error {
    io::Error::other("DACP unavailable or fenced")
}
struct Budget<'a> {
    end: Instant,
    stop: &'a AtomicBool,
}
impl Budget<'_> {
    fn check(&self) -> io::Result<()> {
        if self.stop.load(Ordering::Acquire)
            || crate::CANCEL.load(Ordering::Acquire)
            || Instant::now() >= self.end
        {
            return Err(refused());
        }
        Ok(())
    }
    fn pause(&self, delay: Duration) -> io::Result<()> {
        let pause = Self {
            end: self.end.min(Instant::now() + delay),
            stop: self.stop,
        };
        let _ = pause.wait(-1, 0);
        self.check()
    }
    fn wait(&self, fd: RawFd, events: libc::c_short) -> io::Result<()> {
        loop {
            self.check()?;
            let ms = self
                .end
                .saturating_duration_since(Instant::now())
                .min(TICK)
                .as_millis()
                .max(1);
            let mut p = libc::pollfd {
                fd,
                events,
                revents: 0,
            };
            let n = unsafe { libc::poll(&mut p, 1, ms as libc::c_int) };
            self.check()?;
            if n > 0 {
                if p.revents & events != 0 {
                    return Ok(());
                }
                return Err(refused());
            }
            if n < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Err(refused());
            }
        }
    }
}
fn transient(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}
fn send<W: Write + AsRawFd>(
    stream: &mut W,
    mut bytes: &[u8],
    budget: &Budget<'_>,
) -> io::Result<()> {
    while !bytes.is_empty() {
        budget.wait(stream.as_raw_fd(), libc::POLLOUT)?;
        match stream.write(bytes) {
            Ok(0) => return Err(refused()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if transient(&e) => (),
            Err(_) => return Err(refused()),
        }
    }
    budget.check()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Toggle,
    Pause,
    Play,
    Next,
    Previous,
    Stop,
}
fn parse_http(bytes: &[u8]) -> Result<Key, u16> {
    if bytes.len() > HTTP_MAX || !bytes.ends_with(b"\r\n\r\n") {
        return Err(400);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| 400u16)?;
    let mut lines = text[..text.len() - 4].split("\r\n");
    let request = lines.next().ok_or(400u16)?;
    let path = request
        .strip_prefix("GET ")
        .and_then(|s| s.strip_suffix(" HTTP/1.1"))
        .ok_or(400u16)?;
    let mut names = Vec::new();
    let mut token = false;
    let mut host = false;
    for line in lines {
        if names.len() == 16 {
            return Err(400);
        }
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || !value.bytes().all(|b| (32..=126).contains(&b) || b == b'\t')
        {
            return Err(400);
        }
        let name = name.to_ascii_lowercase();
        if names.contains(&name) {
            return Err(400);
        }
        let value = value.trim_matches([' ', '\t']);
        match name.as_str() {
            "active-remote" if value == ACTIVE_REMOTE => token = true,
            "active-remote" => return Err(403),
            "host" if !value.is_empty() => host = true,
            "content-length" if value == "0" => (),
            "connection"
                if value.eq_ignore_ascii_case("close")
                    || value.eq_ignore_ascii_case("keep-alive") =>
            {
                ()
            }
            "user-agent" | "accept" => (),
            _ => return Err(400), // No body, chunking, upgrades or other endpoints.
        }
        names.push(name);
    }
    if !token {
        return Err(403);
    }
    if !host {
        return Err(400);
    }
    let key = match path {
        "/ctrl-int/1/playpause" => Key::Toggle,
        "/ctrl-int/1/pause" => Key::Pause,
        "/ctrl-int/1/play" => Key::Play,
        "/ctrl-int/1/nextitem" => Key::Next,
        "/ctrl-int/1/previtem" => Key::Previous,
        "/ctrl-int/1/stop" => Key::Stop,
        _ => return Err(404),
    };
    Ok(key)
}
fn read_http(stream: &mut TcpStream, budget: &Budget<'_>) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; HTTP_MAX];
    let mut len = 0;
    while len < bytes.len() {
        budget.wait(stream.as_raw_fd(), libc::POLLIN)?;
        match stream.read(&mut bytes[len..]) {
            Ok(0) => return Err(refused()),
            Ok(n) => {
                len += n;
                if bytes[..len].windows(4).any(|s| s == b"\r\n\r\n") {
                    bytes.truncate(len);
                    return Ok(bytes);
                }
            }
            Err(e) if transient(&e) => (),
            Err(_) => return Err(refused()),
        }
    }
    Err(refused())
}

#[derive(Deserialize)]
struct InfoReply {
    v: u8,
    ok: bool,
    accepted: bool,
    error: Option<String>,
    info: Info,
}
#[derive(Deserialize)]
struct Info {
    instance_id: String,
    backend: String,
}
#[derive(Deserialize)]
struct StatusReply {
    v: u8,
    ok: bool,
    accepted: bool,
    error: Option<String>,
    state: State,
}
#[derive(Deserialize)]
struct State {
    busy: bool,
    load_queued: bool,
    playback: Playback,
}
#[derive(Deserialize)]
struct Playback {
    phase: String,
    generation: u64,
    failed: bool,
    control_pending: bool,
    load_pending: bool,
}
#[derive(Deserialize)]
struct MutationReply {
    v: u8,
    ok: bool,
    accepted: bool,
    error: Option<String>,
}

// cfg.generation is the *helper-local* RTSP epoch, NOT native playback generation.
// Pin native identity once per DSCP START; never rebind it on an incoming key.
struct Catalog {
    path: PathBuf,
    pid: libc::pid_t,
    uid: libc::uid_t,
    instance: String,
    generation: u64,
}
impl Catalog {
    fn connect(&self, budget: &Budget<'_>) -> io::Result<UnixStream> {
        budget.check()?;
        let path = self.path.as_os_str().as_bytes();
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        if path.is_empty() || path.len() >= addr.sun_path.len() || path.contains(&0) {
            return Err(refused());
        }
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (dst, src) in addr.sun_path.iter_mut().zip(path) {
            *dst = *src as libc::c_char;
        }
        let raw = unsafe {
            libc::socket(
                libc::AF_UNIX,
                libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
            )
        };
        if raw < 0 {
            return Err(refused());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let n = unsafe {
            libc::connect(
                fd.as_raw_fd(),
                (&addr as *const libc::sockaddr_un).cast(),
                std::mem::size_of_val(&addr) as libc::socklen_t,
            )
        };
        if n != 0 {
            if io::Error::last_os_error().raw_os_error() != Some(libc::EINPROGRESS) {
                return Err(refused());
            }
            budget.wait(fd.as_raw_fd(), libc::POLLOUT)?;
            let mut error: libc::c_int = 0;
            let mut len = std::mem::size_of_val(&error) as libc::socklen_t;
            if unsafe {
                libc::getsockopt(
                    fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_ERROR,
                    (&mut error as *mut libc::c_int).cast(),
                    &mut len,
                )
            } != 0
                || error != 0
            {
                return Err(refused());
            }
        }
        let stream = UnixStream::from(fd);
        let mut peer: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of_val(&peer) as libc::socklen_t;
        if unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut peer as *mut libc::ucred).cast(),
                &mut len,
            )
        } != 0
            || len as usize != std::mem::size_of_val(&peer)
            || peer.pid != self.pid
            || peer.uid != self.uid
        {
            return Err(refused());
        }
        budget.check()?;
        Ok(stream)
    }
    fn exchange<T: DeserializeOwned>(&self, request: &str, budget: &Budget<'_>) -> io::Result<T> {
        if request.len() > 512 || !request.ends_with('\n') {
            return Err(refused());
        }
        let mut stream = self.connect(budget)?;
        send(&mut stream, request.as_bytes(), budget)?;
        Self::read_reply(&mut stream, budget)
    }
    fn read_reply<T: DeserializeOwned>(
        stream: &mut UnixStream,
        budget: &Budget<'_>,
    ) -> io::Result<T> {
        let mut bytes = vec![0; JSON_MAX];
        let mut len = 0;
        while len < bytes.len() {
            budget.wait(stream.as_raw_fd(), libc::POLLIN)?;
            match stream.read(&mut bytes[len..]) {
                Ok(0) => return Err(refused()),
                Ok(n) => {
                    len += n;
                    if let Some(at) = bytes[..len].iter().position(|b| *b == b'\n') {
                        if at + 1 != len {
                            return Err(refused());
                        }
                        let reply = serde_json::from_slice(&bytes[..at])
                            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
                        budget.check()?;
                        return Ok(reply);
                    }
                }
                Err(e) if transient(&e) => (),
                Err(_) => return Err(refused()),
            }
        }
        Err(refused())
    }
    fn info(&self, budget: &Budget<'_>) -> io::Result<String> {
        let reply: InfoReply = self.exchange("{\"v\":8,\"command\":\"info\"}\n", budget)?;
        let id = reply.info.instance_id;
        if reply.v != 8
            || !reply.ok
            || reply.accepted
            || reply.error.is_some()
            || reply.info.backend != "native"
            || id.len() != 32
            || !id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(refused());
        }
        Ok(id)
    }
    fn status(&self, budget: &Budget<'_>) -> io::Result<State> {
        let reply: StatusReply = self.exchange("{\"v\":8,\"command\":\"status\"}\n", budget)?;
        if reply.v != 8 || !reply.ok || reply.accepted || reply.error.is_some() {
            return Err(refused());
        }
        Ok(reply.state)
    }
    fn pin(
        path: PathBuf,
        pid: libc::pid_t,
        uid: libc::uid_t,
        budget: &Budget<'_>,
    ) -> io::Result<Self> {
        let mut this = Self {
            path,
            pid,
            uid,
            instance: String::new(),
            generation: 0,
        };
        let mut backoff = RETRY_MIN;
        let mut last = None;
        loop {
            budget.check()?;
            let attempt = Budget {
                end: budget.end.min(Instant::now() + REQUEST_CAP),
                stop: budget.stop,
            };
            let result = (|| {
                let instance = this.info(&attempt)?;
                if this.instance.is_empty() {
                    this.instance = instance;
                } else if this.instance != instance {
                    return Err(refused());
                }
                let state = this.status(&attempt)?;
                // A new START can observe any old/transition phase. Wait for
                // native's settled generation; never admit keys while loading.
                let ready = map(Key::Play, &state, state.playback.generation).is_ok();
                pin_diagnostic(if ready { "ready" } else { "waiting" }, &state);
                if ready {
                    this.generation = state.playback.generation;
                }
                last = Some(state);
                Ok(ready)
            })();
            match result {
                Ok(true) => return Ok(this),
                Ok(false) => (),
                Err(error) => {
                    diagnostic(
                        "pin",
                        if error.kind() == io::ErrorKind::InvalidData {
                            "invalid_json"
                        } else {
                            "unavailable"
                        },
                        error.raw_os_error().unwrap_or(0),
                    );
                }
            }
            if let Err(error) = budget.pause(backoff) {
                if let Some(state) = &last {
                    pin_diagnostic("refused", state);
                }
                return Err(error);
            }
            backoff = (backoff * 2).min(RETRY_MAX);
        }
    }
    fn forward(&self, key: Key, budget: &Budget<'_>) -> io::Result<()> {
        if self.info(budget)? != self.instance {
            return Err(refused());
        }
        let state = self.status(budget)?;
        let command = map(key, &state, self.generation)?;
        if let Some(command) = command {
            // Exact v8 field set. Only validated hex and static enum values enter JSON.
            let request = format!(
                "{{\"v\":8,\"command\":\"{command}\",\"instance_id\":\"{}\",\"generation\":{}}}\n",
                self.instance, self.generation
            );
            let mut stream = self.connect(budget)?;
            send(&mut stream, request.as_bytes(), budget)?;
            // Pause/Next can cause DSCP STOP immediately after native accepts.
            // Once sent, drain only this reply under the original deadline so
            // teardown doesn't erase the HTTP acknowledgement of that action.
            // No further native writes/retries after session cancellation.
            let drain = AtomicBool::new(false);
            let reply: MutationReply = Self::read_reply(
                &mut stream,
                &Budget {
                    end: budget.end,
                    stop: &drain,
                },
            )?;
            if reply.v != 8 || !reply.ok || !reply.accepted || reply.error.is_some() {
                return Err(refused());
            }
        }
        Ok(()) // Admission/no-op only, not playback completion.
    }
}
fn pin_diagnostic(result: &str, state: &State) {
    // Whitelist native strings before logging. Never emit an arbitrary reply.
    let phase = match state.playback.phase.as_str() {
        "idle" | "loading" | "playing" | "paused" | "stopping" | "stopped" | "ended" | "failed"
        | "closing" | "closed" => state.playback.phase.as_str(),
        _ => "unknown",
    };
    let _ = writeln!(
        io::stderr().lock(),
        "{}",
        serde_json::json!({
            "event":"disc_dacp_v1", "phase":"pin", "result":result, "code":0,
            "playback_phase":phase, "generation":state.playback.generation,
            "busy":state.busy, "load_queued":state.load_queued,
            "failed":state.playback.failed, "load_pending":state.playback.load_pending,
            "control_pending":state.playback.control_pending
        })
    );
}

fn map(key: Key, state: &State, generation: u64) -> io::Result<Option<&'static str>> {
    let p = &state.playback;
    if generation == 0
        || p.generation != generation
        || state.busy
        || state.load_queued
        || p.failed
        || p.load_pending
        || p.control_pending
    {
        return Err(refused());
    }
    let playing = match p.phase.as_str() {
        "playing" => true,
        "paused" => false,
        _ => return Err(refused()),
    };
    Ok(match key {
        Key::Toggle => Some(if playing { "pause" } else { "resume" }),
        Key::Pause | Key::Stop => {
            if playing {
                Some("pause")
            } else {
                None
            }
        }
        Key::Play => {
            if playing {
                None
            } else {
                Some("resume")
            }
        }
        Key::Next => Some("next"),
        Key::Previous => Some("previous"),
    })
}

// Keep the D-Bus client in the foreground: closing/killing it withdraws the group.
// Linux PDEATHSIG also closes it on helper SIGKILL/abort, including worker death.
struct Publication(Child, bool);
impl Publication {
    fn start(executable: &Path, port: u16) -> io::Result<Self> {
        let mut command = Command::new(executable);
        command
            .args(["--dacp-publish", &port.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let parent = unsafe { libc::getpid() };
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ECHILD));
                }
                Ok(())
            });
        }
        let mut child = Self(command.spawn()?, false);
        let fd = child.0.stdout.as_mut().ok_or_else(refused)?.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(refused());
        }
        Ok(child)
    }
    fn ready(&mut self) -> io::Result<bool> {
        // Keep consuming after R: EOF/HUP can precede waitpid, or stdout can
        // close while the publisher stays alive. Neither may remain in poll().
        let mut byte = [0];
        match self.0.stdout.as_mut().ok_or_else(refused)?.read(&mut byte) {
            Ok(1) if !self.1 && byte[0] == b'R' => self.1 = true,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {},
            _ => return Err(refused()),
        }
        Ok(self.1)
    }
    fn running(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }
}
impl Drop for Publication {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        unsafe {
            libc::kill(self.0.id() as libc::pid_t, libc::SIGTERM);
        }
        let end = Instant::now() + Duration::from_millis(100);
        while self.running() && Instant::now() < end {
            thread::sleep(TICK);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) struct Server {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    wake: Arc<wake::Pipe>,
}
impl Server {
    pub(crate) fn start(path: PathBuf, pid: libc::pid_t, uid: libc::uid_t) -> io::Result<Self> {
        let result = Self::start_with(path, pid, uid, std::env::current_exe()?);
        if let Err(error) = &result {
            diagnostic("worker", "start_failed", error.raw_os_error().unwrap_or(0));
        }
        result
    }
    fn start_with(
        path: PathBuf,
        pid: libc::pid_t,
        uid: libc::uid_t,
        publisher: PathBuf,
    ) -> io::Result<Self> {
        // Stock resolves *only the port* via Avahi and connects to its RTSP peer
        // IP (127.0.0.1 here), not the service's resolved host address. See README.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let wake = Arc::new(wake::Pipe::new()?);
        let worker_wake = Arc::clone(&wake);
        let thread = thread::Builder::new().name("dacp".into()).spawn(move || {
            let _ = guarded("worker", || {
                let stop = &*worker_stop;
                let setup = Budget {
                    end: Instant::now() + PIN_CAP,
                    stop,
                };
                let catalog = match Catalog::pin(path, pid, uid, &setup) {
                    Ok(catalog) => catalog,
                    // pin emits the last observed status on refusal; avoid a
                    // second, context-free refusal hiding that diagnostic.
                    Err(_) => return,
                };
                if setup.check().is_err() {
                    return;
                }
                let Ok(address) = listener.local_addr() else {
                    diagnostic("worker", "address_failed", 0);
                    return;
                };
                let mut publication: Option<Publication> = None;
                let mut recovery_end = Some(Instant::now() + PUBLISH_CAP);
                let mut backoff = RETRY_MIN;
                let mut next_publish = Instant::now();
                while !stop.load(Ordering::Acquire) && !crate::CANCEL.load(Ordering::Acquire) {
                    if let Some(child) = &mut publication {
                        use std::os::unix::process::ExitStatusExt;
                        let exited = match child.0.try_wait() {
                            Ok(None) => false,
                            Ok(Some(status)) => {
                                diagnostic("publish", "exited", status.into_raw());
                                true
                            }
                            Err(error) => {
                                diagnostic(
                                    "publish",
                                    "wait_failed",
                                    error.raw_os_error().unwrap_or(0),
                                );
                                true
                            }
                        };
                        if exited {
                            publication = None;
                            recovery_end.get_or_insert(Instant::now() + PUBLISH_CAP);
                            next_publish = Instant::now() + backoff;
                            backoff = (backoff * 2).min(RETRY_MAX);
                        }
                    }
                    if let Some(child) = &mut publication {
                        match child.ready() {
                            Ok(true) => { recovery_end = None; backoff = RETRY_MIN; },
                            Ok(false) => {},
                            Err(_) => {
                                publication = None; // Drop joins the failed publisher.
                                recovery_end.get_or_insert(Instant::now() + PUBLISH_CAP);
                                next_publish = Instant::now() + backoff;
                                backoff = (backoff * 2).min(RETRY_MAX);
                            },
                        }
                    }
                    if recovery_end.is_some_and(|end| Instant::now() >= end) {
                        diagnostic("publish", "exhausted", 0);
                        return;
                    }
                    if publication.is_none() && Instant::now() >= next_publish {
                        match Publication::start(&publisher, address.port()) {
                            Ok(child) => {
                                publication = Some(child);
                                diagnostic("publish", "spawned", i32::from(address.port()));
                            }
                            Err(error) => {
                                diagnostic(
                                    "publish",
                                    "spawn_failed",
                                    error.raw_os_error().unwrap_or(0),
                                );
                                next_publish = Instant::now() + backoff;
                                backoff = (backoff * 2).min(RETRY_MAX);
                            }
                        }
                    }
                    // The publisher's stdout closes on exit; no periodic waitpid needed.
                    let mut fds = [
                        libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                        libc::pollfd { fd: worker_wake.0.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                        libc::pollfd { fd: wake::signal_fd(), events: libc::POLLIN, revents: 0 },
                        libc::pollfd { fd: publication.as_ref().and_then(|c| c.0.stdout.as_ref()).map_or(-1, AsRawFd::as_raw_fd), events: libc::POLLIN, revents: 0 },
                    ];
                    let deadline = if publication.is_none() { Some(next_publish) } else { None };
                    let deadline = deadline.into_iter().chain(recovery_end).min();
                    let ms = deadline.map_or(-1, |d| d.saturating_duration_since(Instant::now()).as_millis().max(1).min(i32::MAX as u128) as i32);
                    let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
                    if n < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted { return; }
                    if fds[0].revents & libc::POLLIN == 0 { continue; }
                    let (mut stream, peer) = match listener.accept() {
                        Ok(accepted) => accepted,
                        Err(error) if transient(&error) => continue,
                        Err(error) => {
                            diagnostic(
                                "worker",
                                "accept_failed",
                                error.raw_os_error().unwrap_or(0),
                            );
                            return;
                        }
                    };
                    if peer.ip() != Ipv4Addr::LOCALHOST || stream.set_nonblocking(true).is_err() {
                        diagnostic("request", "peer_refused", 0);
                        continue;
                    }
                    let started = Instant::now();
                    let request = Budget {
                        end: started + REQUEST_CAP,
                        stop,
                    };
                    let header = Budget {
                        end: Instant::now() + HEADER_CAP,
                        stop,
                    };
                    let code = guarded("request", || match read_http(&mut stream, &header) {
                        Ok(bytes) => match parse_http(&bytes) {
                            Ok(key) => {
                                // Reserve reply time even if native exhausts its budget.
                                let control = Budget {
                                    end: started + (REQUEST_CAP - Duration::from_millis(25)),
                                    stop,
                                };
                                match catalog.forward(key, &control) {
                                    Ok(()) => 204,
                                    Err(error) => {
                                        diagnostic(
                                            "forward",
                                            if error.kind() == io::ErrorKind::InvalidData {
                                                "invalid_json"
                                            } else {
                                                "refused"
                                            },
                                            error.raw_os_error().unwrap_or(0),
                                        );
                                        409
                                    }
                                }
                            }
                            Err(code) => {
                                diagnostic("request", "refused", i32::from(code));
                                code
                            }
                        },
                        Err(_) => {
                            diagnostic("request", "read_failed", 400);
                            400
                        }
                    })
                    .unwrap_or(500);
                    let reason = match code {
                        204 => "No Content",
                        403 => "Forbidden",
                        404 => "Not Found",
                        409 => "Conflict",
                        500 => "Internal Server Error",
                        _ => "Bad Request",
                    };
                    let reply = format!(
                        "HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let drain = AtomicBool::new(false);
                    if send(
                        &mut stream,
                        reply.as_bytes(),
                        &Budget {
                            end: request.end,
                            stop: &drain,
                        },
                    )
                    .is_err()
                    {
                        diagnostic("request", "reply_failed", i32::from(code));
                    }
                }
            });
        })?;
        Ok(Self {
            stop,
            thread: Some(thread),
            wake,
        })
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) fn pure_checks() -> io::Result<usize> {
    let request = format!(
        "GET /ctrl-int/1/nextitem HTTP/1.1\r\nHost: 127.0.0.1\r\nActive-Remote: {ACTIVE_REMOTE}\r\n\r\n"
    );
    if parse_http(request.as_bytes()) != Ok(Key::Next)
        || parse_http(request.replace(ACTIVE_REMOTE, "0").as_bytes()) != Err(403)
    {
        return Err(refused());
    }
    let state = State {
        busy: false,
        load_queued: false,
        playback: Playback {
            phase: "playing".into(),
            generation: 42,
            failed: false,
            load_pending: false,
            control_pending: false,
        },
    };
    if map(Key::Stop, &state, 42)? != Some("pause") || map(Key::Next, &state, 41).is_ok() {
        return Err(refused());
    }
    Ok(4)
}

#[cfg(test)]
#[path = "../tests/dacp_cases.rs"]
mod tests;
