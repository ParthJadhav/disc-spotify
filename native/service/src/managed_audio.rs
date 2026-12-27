//! Optional direct-child ownership within the native persistent service lifetime.
//! No stock mode changes, restart loop, capture, credential access or discard fallback.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::watch;

const PEM: &[u8] = include_bytes!("receiver-public.pem");
#[cfg(test)]
const TICK: Duration = Duration::from_millis(25);
const STARTUP: Duration = Duration::from_secs(5);
const TERM_GRACE: Duration = Duration::from_secs(5);
const PIPE_GRACE: Duration = Duration::from_millis(750);
// A stream fault ends the helper process. Revoke admission before the
// player publishes the failure, even if EOF/SIGCHLD has not arrived yet.
// Arc identity also protects a replacement from a late close (even PID reuse).
pub(crate) struct ReadyHelper {
    pub(crate) pid: u32,
}
static READY: Mutex<Option<Arc<ReadyHelper>>> = Mutex::new(None);

fn readiness() -> std::sync::MutexGuard<'static, Option<Arc<ReadyHelper>>> {
    READY.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn ready_helper() -> Option<Arc<ReadyHelper>> {
    readiness().clone()
}

impl ReadyHelper {
    pub(crate) fn revoke(self: &Arc<Self>) {
        readiness().take_if(|current| Arc::ptr_eq(current, self));
    }
}

fn available() -> bool {
    readiness().is_some()
}
fn fault() -> io::Error {
    io::Error::other("managed audio helper unavailable")
}

fn config(path: &Path) -> io::Result<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let name = path.as_os_str().as_bytes();
    if !path.is_absolute() || name.is_empty() || name.len() > 107 || name.contains(&0) {
        return Err(fault());
    }
    let mut frame = b"DABR\x01\0\0\0".to_vec();
    frame.extend_from_slice(&std::process::id().to_be_bytes());
    frame.extend_from_slice(&unsafe { libc::geteuid() }.to_be_bytes());
    frame.extend_from_slice(&1u64.to_be_bytes()); // Helper-local seed, not a Spotify generation.
    frame.extend_from_slice(&5000u32.to_be_bytes()); // Resident socket-identity audit window; accept itself blocks.
    frame.extend_from_slice(&5000u32.to_be_bytes());
    frame.extend_from_slice(&(PEM.len() as u32).to_be_bytes());
    frame.extend_from_slice(&(name.len() as u16).to_be_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(PEM);
    frame.extend_from_slice(name);
    Ok(frame)
}

fn executable(path: &Path) -> io::Result<File> {
    for parent in path.ancestors().skip(1) {
        if !fs::symlink_metadata(parent)?.is_dir() {
            return Err(fault());
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    let named = fs::symlink_metadata(path)?;
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o022 != 0
        || m.mode() & 0o100 == 0
        || (m.dev(), m.ino()) != (named.dev(), named.ino())
    {
        return Err(fault());
    }
    Ok(file)
}

fn socket_identity(path: &Path) -> io::Result<(u64, u64)> {
    let parent = fs::symlink_metadata(path.parent().ok_or_else(fault)?)?;
    let m = fs::symlink_metadata(path)?;
    if !parent.is_dir()
        || parent.uid() != unsafe { libc::geteuid() }
        || parent.mode() & 0o7777 != 0o700
        || !m.file_type().is_socket()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o7777 != 0o600
        || m.nlink() != 1
    {
        return Err(fault());
    }
    Ok((m.dev(), m.ino()))
}

// Only lifecycle fields are consumed. Accounting remains the helper's protocol,
// not a second PCM/health oracle. serde rejects duplicate lifecycle fields.
#[derive(serde::Deserialize)]
struct Report {
    state: u8,
    kind: u8,
    entropy_ready: bool,
    cleanup_confirmed: bool,
    #[serde(default)] start_phase: u8,
    #[serde(default)] start_error: u8,
    #[serde(default)] start_elapsed_ms: u64,
    #[serde(default)] start_completed_ms: [u64; 5],
    sender: Option<crate::helper_timing::SenderTiming>,
}

fn helper_report_line(report: &Report) -> String {
    format!("{{\"event\":\"disc_managed_helper_report_v1\",\"state\":{},\"kind\":{},\"entropy_ready\":{},\"cleanup_confirmed\":{},\"start_phase\":{},\"start_error\":{},\"start_elapsed_ms\":{},\"start_completed_ms\":[{},{},{},{},{}]}}\n",
        report.state, report.kind, report.entropy_ready, report.cleanup_confirmed,
        report.start_phase, report.start_error, report.start_elapsed_ms,
        report.start_completed_ms[0], report.start_completed_ms[1], report.start_completed_ms[2], report.start_completed_ms[3], report.start_completed_ms[4])
}
fn packet_timing_line(report: &Report) -> Option<String> {
    let sender = serde_json::to_string(&report.sender?).ok()?;
    match (report.state, report.kind) {
        (3 | 4, 0) => Some(format!("{{\"event\":\"disc_sender_timing_v1\",\"state\":{},\"sender\":{sender}}}", report.state)),
        (5, kind) if kind != 0 => Some(format!("{{\"event\":\"disc_sender_fault_v1\",\"state\":5,\"kind\":{kind},\"sender\":{sender}}}")),
        _ => None,
    }
}

fn helper_report_diagnostic(report: &Report) {
    if !crate::helper_timing::enabled() { return; }
    let line = helper_report_line(report);
    if line.len() <= 512 { librespot_core::disc_eprintln!("{}",line.trim_end_matches('\n')); }
    if let Some(line) = packet_timing_line(report) {
        if line.len() <= 512 { librespot_core::disc_eprintln!("{}", line); }
    }
}

struct Owner {
    watches: [tokio::io::unix::AsyncFd<OwnedFd>;2],
    child: Child,
    input: Option<ChildStdin>,
    output: ChildStdout,
    errors: ChildStderr,
    _executable: Option<File>,
    path: PathBuf,
    frame: Vec<u8>,
    sent: usize,
    line: Vec<u8>,
    late_fault_lines: u8,
    nonblocking: bool,
    eof: [bool; 2],
    drain_again: bool,
    exit: Option<ExitStatus>,
    socket: Option<(u64, u64)>,
    startup_socket: Option<crate::service_config::StartupSocket>,
    ready: bool,
    shutdown_seen: bool,
    stopping: bool,
    forced: bool,
    failed: bool,
    deadline: Instant,
}

impl Owner {
    async fn activity(&self, deadline: Instant) {
        if self.drain_again {
            // We consumed a readiness edge but stopped before WouldBlock.
            // Let Stop, other tasks and deadlines run, then resume without
            // waiting for another write or the periodic identity audit.
            return tokio::task::yield_now().await;
        }
        async fn readable(fd: &tokio::io::unix::AsyncFd<OwnedFd>, eof: bool) {
            if eof { std::future::pending::<()>().await; }
            match fd.readable().await {
                Ok(mut ready) => ready.clear_ready(),
                // A failed registration must not become an always-ready arm.
                // The owner still gets its bounded lifecycle/identity audit.
                Err(_) => std::future::pending::<()>().await,
            }
        }
        tokio::select! {
            _=readable(&self.watches[0], self.eof[0])=>{},
            _=readable(&self.watches[1], self.eof[1])=>{},
            _=tokio::time::sleep_until(deadline.into())=>{},
        }
    }
    fn spawn(mut command: Command, path: PathBuf, file: Option<File>) -> io::Result<Self> {
        readiness().take();
        // An existing node is never adopted or removed by this owner.
        let startup_socket = crate::service_config::StartupSocket::vacant(&path).map_err(|_| fault())?;
        let frame = config(&path)?;
        let parent = unsafe { libc::getpid() };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        unsafe {
            command.pre_exec(move || {
                // Do not pass the spool owner's OOM preference to the helper.
                // Only async-signal-safe syscalls are used after fork.
                let fd = libc::open(c"/proc/self/oom_score_adj".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
                if fd < 0 { return Err(io::Error::last_os_error()); }
                let result = libc::write(fd, b"0".as_ptr().cast(), 1);
                let error = io::Error::last_os_error();
                libc::close(fd);
                if result != 1 { return Err(error); }

                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ECHILD));
                }
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        // Stdio::piped guarantees these handles on a successful spawn.
        let input = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        let errors = child.stderr.take().expect("piped stderr");
        let nonblocking = [input.as_raw_fd(), output.as_raw_fd(), errors.as_raw_fd()]
            .into_iter()
            .all(|fd| {
                let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
                flags >= 0
                    && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == 0
            });
        let watch = |fd| -> io::Result<_> {
            let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
            if duplicate < 0 { return Err(io::Error::last_os_error()); }
            tokio::io::unix::AsyncFd::new(unsafe { OwnedFd::from_raw_fd(duplicate) })
        };
        let watches = match (watch(output.as_raw_fd()), watch(errors.as_raw_fd())) {
            (Ok(a), Ok(b)) => [a,b],
            _ => { let _=child.kill(); let _=child.wait(); return Err(fault()); }
        };
        Ok(Self {
            watches,
            child,
            input: Some(input),
            output,
            errors,
            _executable: file,
            path,
            frame,
            sent: 0,
            line: Vec::new(),
            late_fault_lines: if crate::helper_timing::enabled() { 4 } else { 0 },
            nonblocking,
            eof: [false; 2],
            drain_again: false,
            exit: None,
            socket: None,
            startup_socket: Some(startup_socket),
            ready: false,
            shutdown_seen: false,
            stopping: false,
            forced: false,
            failed: !nonblocking,
            deadline: Instant::now() + STARTUP,
        })
    }

    fn report(&mut self) -> io::Result<()> {
        let report: Report = serde_json::from_slice(&self.line).map_err(|_| fault())?;
        helper_report_diagnostic(&report);
        if report.kind != 0 || !(1..=6).contains(&report.state) || report.state == 5 {
            return Err(fault());
        }
        match report.state {
            1 if !self.stopping && report.entropy_ready && !report.cleanup_confirmed => {
                let identity = socket_identity(&self.path)?;
                if self.socket.is_some_and(|before| before != identity) {
                    return Err(fault());
                }
                self.socket = Some(identity);
                // Reports queued before a failed exchange cannot re-admit this child.
                if !self.ready {
                    self.ready = true;
                    *readiness() = Some(Arc::new(ReadyHelper { pid: self.child.id() }));
                }
            }
            // STOP may have queued the next LISTENING before our TERM. The
            // helper may already have unlinked its socket when we drain it.
            // Consume that earlier report without reopening playback admission.
            1 if self.stopping
                && self.ready
                && report.entropy_ready
                && !report.cleanup_confirmed => {}
            6 if self.stopping && report.cleanup_confirmed => self.shutdown_seen = true,
            2..=4 if self.ready && !report.cleanup_confirmed => {}
            _ => return Err(fault()),
        }
        Ok(())
    }

    // The helper closes its PCM socket before publishing the failure. The
    // owner may already be retiring it. Look past a few queued reports for
    // one final diagnostic, without accepting ANY lifecycle transitions.
    fn observe_late_fault(&mut self) {
        self.late_fault_lines -= 1;
        if let Ok(report) = serde_json::from_slice::<Report>(&self.line) {
            if report.state == 5 && report.kind != 0 {
                self.late_fault_lines = 0;
                helper_report_diagnostic(&report);
            }
        }
    }

    fn drain(&mut self, parse: bool) -> io::Result<()> {
        if !self.nonblocking {
            return Err(fault());
        }
        // Limit syscalls as well as bytes. A noisy child can keep a pipe
        // readable indefinitely, including while we are trying to reap it.
        const READS_PER_STREAM: usize = 32;
        let mut block = [0u8; 1024];
        self.drain_again = false;
        for stream in 0..2 {
            if self.eof[stream] {
                continue;
            }
            for read in 1..=READS_PER_STREAM {
                let result = if stream == 0 {
                    self.output.read(&mut block)
                } else {
                    self.errors.read(&mut block)
                };
                match result {
                    Ok(0) => {
                        self.eof[stream] = true;
                        break;
                    }
                    Ok(n) if stream == 0 && (parse || self.late_fault_lines != 0) => {
                        for &byte in &block[..n] {
                            if byte == b'\n' {
                                if parse {
                                    if let Err(error) = self.report() {
                                        self.late_fault_lines = 0;
                                        return Err(error);
                                    }
                                } else {
                                    self.observe_late_fault();
                                }
                                self.line.clear();
                                if !parse && self.late_fault_lines == 0 { break; }
                            } else {
                                if self.line.len() == 2048 {
                                    self.late_fault_lines = 0;
                                    if !parse {
                                        // Diagnostics never truncate the actual pipe drain.
                                        self.line.clear();
                                        break;
                                    }
                                    return Err(fault());
                                }
                                self.line.push(byte);
                            }
                        }
                    }
                    Ok(_) => {} // Stderr, including private implementation output, is discarded.
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
                if read == READS_PER_STREAM {
                    self.drain_again = true;
                }
            }
        }
        Ok(())
    }

    fn poll(&mut self) -> io::Result<()> {
        if self.failed {
            return Err(fault());
        }
        if let Some(input) = self.input.as_mut() {
            match input.write(&self.frame[self.sent..]) {
                Ok(0) => return Err(fault()),
                Ok(n) => self.sent += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e),
            }
            if self.sent == self.frame.len() {
                self.input.take();
                self.frame.clear();
            }
        }
        self.drain(true)?;
        self.exit = self.child.try_wait()?;
        if self.exit.is_some()
            || self.eof[0]
            || self.eof[1]
            || (!self.ready && Instant::now() >= self.deadline)
        {
            return Err(fault());
        }
        if let Some(identity) = self.socket {
            if socket_identity(&self.path)? != identity {
                return Err(fault());
            }
        }
        Ok(())
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        readiness().take();
        self.stopping = true;
        let mut child_signal=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child())?;
        self.input.take();
        if self.exit.is_none() {
            self.exit = self.child.try_wait()?;
        }
        if self.exit.is_none() {
            // This still-unreaped direct child's PID cannot be reused underneath us.
            let result = unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
            if result != 0 && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
                self.failed = true;
            }
        }
        let mut signal_open = true;
        let deadline = Instant::now() + TERM_GRACE;
        while self.exit.is_none() {
            if self.drain(!self.failed).is_err() {
                self.failed = true;
            }
            self.exit = self.child.try_wait()?;
            if self.exit.is_none() && !self.forced && Instant::now() >= deadline {
                self.child.kill()?;
                self.forced = true;
            }
            if self.exit.is_none() {
                tokio::select! {
                    signal=child_signal.recv(),if signal_open=>{signal_open=signal.is_some();},
                    _=self.activity(if self.forced { Instant::now()+PIPE_GRACE } else { deadline })=>{},
                }
            }
        }
        let pipes_end = Instant::now() + PIPE_GRACE;
        while self.eof != [true; 2] && Instant::now() < pipes_end {
            if self.drain(!self.failed).is_err() {
                self.failed = true;
            }
            if self.eof != [true; 2] {
                self.activity(pipes_end).await;
            }
        }
        if self.failed
            || self.forced
            || !self.exit.is_some_and(|s| s.success())
            || self.eof != [true; 2]
            || !self.line.is_empty()
            || !self.shutdown_seen
            || fs::symlink_metadata(&self.path).err().map(|e| e.kind())
                != Some(io::ErrorKind::NotFound)
        {
            return Err(fault());
        }
        Ok(())
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        readiness().take();
        // Exceptional unwinding is never reported as a normal join.
        if self.exit.is_none() {
            let _ = self.child.kill();
            let _ = self.child.try_wait();
        }
    }
}

include!("managed_audio_recovery.rs");

#[cfg(test)]
mod tests {
    use super::*;
    include!("audio_helper_containment_tests.rs");
    const FAKE: &str = r#"
import os,signal,socket,struct,sys
def read(n):
 data=b''
 while len(data)<n:
  block=sys.stdin.buffer.read(n-len(data))
  if not block: raise RuntimeError('short config')
  data+=block
 return data
h=read(40)
assert h[:8]==b'DABR\1\0\0\0'
assert struct.unpack('>II',h[8:16])==(os.getppid(),os.geteuid())
pem=read(struct.unpack('>I',h[32:36])[0])
assert pem.startswith(b'-----BEGIN PUBLIC KEY-----\n')
path=os.fsdecode(read(struct.unpack('>H',h[36:38])[0]))
os.umask(0o077); server=socket.socket(socket.AF_UNIX);server.bind(path)
if sys.argv[1]=='before-chmod': os._exit(1)
os.chmod(path,0o600)
if sys.argv[1]=='before-listening': os._exit(1)
def report(state,clean):
 print('{"state":%d,"kind":0,"entropy_ready":true,"cleanup_confirmed":%s}'%(state,str(clean).lower()),flush=True)
# TERM can arrive while print is still flushing the readiness report.
# Consume it synchronously so the final report cannot re-enter stdout.
signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGTERM})
plays=sys.argv[1] in ('pcm','exit-on-pause','between-data','before-ack','seek-wait','no-stop','start-wait','start-drain')
if plays or sys.argv[1] in ('reject-start','streams','late-fault'): server.listen(1)
if sys.argv[1]=='seek-wait':
 import time
 for _ in range(200):
  if os.path.exists(path+'.seek'): break
  time.sleep(.01)
 else: raise AssertionError('seek not admitted')
if sys.argv[1]=='bad': print('{}',flush=True)
elif sys.argv[1]!='silent': report(1,False)
if sys.argv[1]=='late-fault':
 with server.accept()[0]: pass
if sys.argv[1]=='reject-start':
 with server.accept()[0] as conn:
  assert conn.recv(20,socket.MSG_WAITALL)[:6]==b'DSCP\x02\x01'
  # Simulate an earlier queued LISTENING report and delayed process exit.
  report(1,False)
  conn.sendall(b'?'*12)
def play_one(mode):
 with server.accept()[0] as conn:
  conn.settimeout(5)
  frames=0
  flush_needed=mode=='seek-wait'
  while True:
   header=conn.recv(12,socket.MSG_WAITALL)
   assert header[:5]==b'DSCP\x02'
   op=header[5]
   size=int.from_bytes(header[8:12],'little')
   assert op in (1,2,3,4) and size<=4096
   assert len(conn.recv(size,socket.MSG_WAITALL))==size
   if op==1 and mode=='start-drain':
    import time
    open(path+'.starting','xb').close()
    for _ in range(200):
     if os.path.exists(path+'.allow-start'): break
     time.sleep(.005)
    else: raise AssertionError('pause never arrived')
   if op==1 and mode=='start-wait':
    open(path+'.starting','xb').close()
    assert conn.recv(1)==b''
    open(path+'.start-closed','xb').close()
    os._exit(1)
   if op==4 and mode=='no-stop': os._exit(1)
   if mode=='start-drain' and op!=1:
    assert op==4 and frames==0
    open(path+'.stopped','xb').close()
   if op==3:
    assert flush_needed and frames==0
    flush_needed=False
   if op==2: assert not flush_needed
   if op==2: frames+=1
   if frames==8:
    if mode=='before-ack': os._exit(1)
    if mode=='between-data': conn.shutdown(socket.SHUT_RD)
   conn.sendall(b'DSCP\x02'+bytes([op|128])+bytes(6))
   if frames==8 and mode=='between-data': os._exit(1)
   if op==4: break
  assert frames>0 or mode=='start-drain'
 if mode=='exit-on-pause': os._exit(1)
if plays:
 play_one(sys.argv[1])
 if sys.argv[1]=='start-drain': play_one('pcm')
if sys.argv[1]=='streams':
 for good_stop in (True,False):
  with server.accept()[0] as conn:
   start=conn.recv(20,socket.MSG_WAITALL)
   assert start[:6]==b'DSCP\x02\x01'
   conn.sendall(b'DSCP\x02\x81'+bytes(6))
   stop=conn.recv(12,socket.MSG_WAITALL)
   if not stop: break
   assert stop[:6]==b'DSCP\x02\x04'
   if good_stop: conn.sendall(b'DSCP\x02\x84'+bytes(6))
if sys.argv[1]=='early': sys.exit(0)
if sys.argv[1]=='uncooperative':
 while True: signal.pause()
signal.sigwait({signal.SIGTERM})
if sys.argv[1]=='late-fault':
 report(1,False)
 for _ in range(2):
  print('{"state":5,"kind":9,"entropy_ready":true,"cleanup_confirmed":true,"sender":{"packets":0,"span_us":0,"max_gap_us":0,"under_1_ms":0,"over_30_ms":0,"over_100_ms":0,"keepalives":1,"keepalive_error":10,"private":"omit-this"}}',flush=True)
if sys.argv[1]=='burst':
 sys.stderr.buffer.write(b'x'*262144);sys.stderr.buffer.flush()
 for _ in range(1600): report(2,False)
if sys.argv[1]=='queued': report(1,False)
server.close();os.unlink(path);report(6,True)
"#;
    pub(super) fn fixture(mode: &str) -> (PathBuf, Owner) {
        let directory = std::env::temp_dir().join(format!(
            "disc-managed-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let owner = spawn_fixture(&directory, mode).unwrap();
        (directory, owner)
    }
    fn spawn_fixture(directory: &Path, mode: &str) -> io::Result<Owner> {
        let mut command = Command::new("/usr/bin/python3");
        command.args(["-I", "-S", "-B", "-c", FAKE, mode]);
        Owner::spawn(command, directory.join("audio.sock"), None)
    }
    #[tokio::test(flavor="current_thread")]
    async fn one_drain_consumes_more_than_eight_kib_from_both_streams() {
        use std::os::unix::net::UnixStream;
        let (directory,mut owner)=fixture("normal");
        let until=Instant::now()+Duration::from_secs(2);
        while !owner.ready {owner.poll().unwrap();assert!(Instant::now()<until);tokio::time::sleep(TICK).await;}
        let (out,mut out_writer)=UnixStream::pair().unwrap();
        let (err,mut err_writer)=UnixStream::pair().unwrap();
        out.set_nonblocking(true).unwrap();err.set_nonblocking(true).unwrap();
        out_writer.write_all(&[b'x';24576]).unwrap();err_writer.write_all(&[b'x';24576]).unwrap();
        let output=std::mem::replace(&mut owner.output,ChildStdout::from(OwnedFd::from(out)));
        let errors=std::mem::replace(&mut owner.errors,ChildStderr::from(OwnedFd::from(err)));
        owner.late_fault_lines = 4; // Simulate diagnostic-only retirement with an oversized record.
        owner.drain(false).unwrap();
        assert_eq!(owner.late_fault_lines, 0);
        assert!(owner.line.is_empty());
        let mut byte=[0];
        assert_eq!(owner.output.read(&mut byte).unwrap_err().kind(),io::ErrorKind::WouldBlock);
        assert_eq!(owner.errors.read(&mut byte).unwrap_err().kind(),io::ErrorKind::WouldBlock);
        owner.output=output;owner.errors=errors;
        owner.shutdown().await.unwrap();drop(owner);fs::remove_dir(directory).unwrap();
    }
    #[test]
    fn config_binds_native_identity_and_public_asset() {
        let frame = config(Path::new("/usr/data/disc-spotify/audio.sock")).unwrap();
        assert_eq!(&frame[..8], b"DABR\x01\0\0\0");
        assert_eq!(&frame[8..12], &std::process::id().to_be_bytes());
        assert_eq!(&frame[12..16], &unsafe { libc::geteuid() }.to_be_bytes());
        assert_eq!(&frame[40..40 + PEM.len()], PEM);
    }
    #[test]
    fn managed_audio_is_explicit_and_never_discard() {
        use crate::service_config::Settings;
        let parse = |flags: &[&str]| Settings::parse(flags.iter().map(|s| (*s).to_owned()));
        assert!(parse(&[]).is_ok_and(|settings| !settings.manage_audio_helper));
        assert!(
            parse(&["--manage-audio-helper"]).is_ok_and(|settings| settings.manage_audio_helper)
        );
        assert!(parse(&["--manage-audio-helper", "--manage-audio-helper"]).is_err());
        assert!(parse(&["--manage-audio-helper", "--simulation-discard"]).is_err());
        assert!(parse(&["--simulation-discard", "--manage-audio-helper"]).is_err());
    }
    #[test]
    fn preexisting_socket_path_is_never_adopted_or_deleted() {
        let directory =
            std::env::temp_dir().join(format!("disc-managed-stale-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("audio.sock");
        fs::write(&path, b"not ours").unwrap();
        assert!(Owner::spawn(Command::new("/nonexistent"), path.clone(), None).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"not ours");
        fs::remove_file(path).unwrap();
        fs::remove_dir(directory).unwrap();
    }
    #[tokio::test(flavor = "current_thread")]
    async fn helper_does_not_inherit_spool_owner_oom_score() {
        if std::env::var_os("DISC_OOM_TEST_CHILD").is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "managed_audio::tests::helper_does_not_inherit_spool_owner_oom_score", "--nocapture"])
                .env("DISC_OOM_TEST_CHILD", "1").output().unwrap();
            assert!(output.status.success(), "{}\n{}",
                String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            return;
        }
        fs::write("/proc/self/oom_score_adj", b"1000").unwrap();
        let (directory, mut owner) = fixture("healthy");
        while !owner.ready { owner.poll().unwrap(); tokio::time::sleep(TICK).await; }
        assert_eq!(fs::read_to_string(format!("/proc/{}/oom_score_adj", owner.child.id())).unwrap().trim(), "0");
        assert_eq!(fs::read_to_string("/proc/self/oom_score_adj").unwrap().trim(), "1000");
        owner.shutdown().await.unwrap();
        drop(owner);
        fs::remove_dir(directory).unwrap();
    }
    #[tokio::test(flavor = "current_thread")]
    async fn fake_helper_readiness_and_normal_reap() {
        for mode in ["healthy", "queued"] {
            let (directory, mut owner) = fixture(mode);
            while !owner.ready {
                owner.poll().unwrap();
                tokio::time::sleep(TICK).await;
            }
            assert!(available());
            owner.shutdown().await.unwrap();
            assert!(!available());
            assert!(owner.exit.is_some());
            assert!(!owner.forced);
            drop(owner);
            fs::remove_dir(directory).unwrap();
        }
    }
    #[tokio::test(flavor = "current_thread")]
    async fn late_helper_fault_is_observed_once_without_readmission() {
        // Isolate both the diagnostic flag and the process-wide readiness slot.
        if std::env::var_os("DISC_TEST_LATE_FAULT").is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "managed_audio::tests::late_helper_fault_is_observed_once_without_readmission", "--nocapture"])
                .env("DISC_TEST_LATE_FAULT", "1").env("DISC_PLAYBACK_DIAGNOSTIC", "1")
                .output().unwrap();
            let lines = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{lines}");
            assert_eq!(lines.matches("disc_sender_fault_v1").count(), 1, "{lines}");
            assert_eq!(lines.matches("disc_managed_helper_report_v1").count(), 2);
            assert!(lines.contains("\"keepalive_error\":10"));
            assert!(!lines.contains("omit-this"));
            return;
        }
        let (directory, mut owner) = fixture("late-fault");
        while !owner.ready {
            owner.poll().unwrap();
            tokio::time::sleep(TICK).await;
        }
        let mut client = std::os::unix::net::UnixStream::connect(&owner.path).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        assert_eq!(client.read(&mut [0u8; 1]).unwrap(), 0);
        readiness().take();
        owner.failed = true;
        assert!(owner.shutdown().await.is_err());
        assert!(!available() && !owner.shutdown_seen);
        assert!(owner.exit.is_some() && !owner.forced);
        drop(owner);
        fs::remove_dir(directory).unwrap();
    }
    #[tokio::test(flavor = "current_thread")]
    async fn fake_helper_faults_fence_and_reap_without_restart() {
        for mode in ["bad", "early", "silent"] {
            let (directory, mut owner) = fixture(mode);
            if mode == "silent" {
                owner.deadline = Instant::now() + Duration::from_millis(150);
            }
            while owner.poll().is_ok() {
                tokio::time::sleep(TICK).await;
            }
            owner.failed = true;
            assert!(owner.shutdown().await.is_err());
            assert!(!available());
            assert!(owner.exit.is_some());
            drop(owner);
            // A premature helper exit may leave its own stale socket. Owner never deletes it.
            let _ = fs::remove_file(directory.join("audio.sock"));
            fs::remove_dir(directory).unwrap();
        }
    }
    #[tokio::test(flavor = "current_thread")]
    async fn forced_cleanup_is_reaped_but_never_normal_success() {
        let (directory, mut owner) = fixture("uncooperative");
        while !owner.ready {
            owner.poll().unwrap();
            tokio::time::sleep(TICK).await;
        }
        assert!(owner.shutdown().await.is_err());
        assert!(owner.forced);
        assert!(owner.exit.is_some());
        assert!(!available());
        drop(owner);
        fs::remove_file(directory.join("audio.sock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}

#[cfg(test)]
mod playback_diagnostic_tests {
    #[test]
    fn packet_timing_keeps_failed_output_separate_from_flush_or_stop() {
        let mut report: super::Report = serde_json::from_str(r#"{"state":4,"kind":0,"entropy_ready":true,"cleanup_confirmed":false,"private":"no","sender":{"packets":43,"span_us":500000,"max_gap_us":100005,"under_1_ms":12,"over_30_ms":2,"over_100_ms":1,"private":"no"}}"#).unwrap();
        let line = super::packet_timing_line(&report).unwrap();
        assert!(line.len() <= 512 && !line.contains("private"));
        let json: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(json["event"], "disc_sender_timing_v1");
        assert_eq!(json["sender"]["packets"], 43);
        assert_eq!(json["sender"]["over_100_ms"], 1);
        // The original timing helper has no gap position or padding interval.
        assert_eq!(json["sender"]["max_gap_packet"], 0);
        assert_eq!(json["sender"]["padded_stop_gap_us"], 0);
        assert_eq!(json["sender"]["keepalives"], 0);
        report.state = 5;
        assert!(super::packet_timing_line(&report).is_none());
        report.kind = 9;
        report.sender.as_mut().unwrap().keepalive_error = 10;
        let fault = super::packet_timing_line(&report).unwrap();
        assert!(fault.len() <= 512 && !fault.contains("private"));
        let parsed: serde_json::Value = serde_json::from_str(&fault).unwrap();
        assert_eq!(parsed["event"], "disc_sender_fault_v1");
        assert_eq!(parsed["kind"], 9);
        assert_eq!(parsed["sender"]["keepalive_error"], 10);
        report.kind = 0;
        report.state = 3;
        assert!(super::packet_timing_line(&report).is_some());
        report.state = 6;
        assert!(super::packet_timing_line(&report).is_none());
        report.state = 4;
        report.sender = None;
        assert!(super::packet_timing_line(&report).is_none());
    }
    #[test]
    fn start_budget_report_diagnostic_selects_only_public_fields() {
        let report: super::Report = serde_json::from_str(r#"{"state":5,"kind":9,"entropy_ready":true,"cleanup_confirmed":false,"private_track":"not_for_output"}"#).unwrap();
        let line = super::helper_report_line(&report);
        let json: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert!(line.len() <= 512 && line.ends_with('\n') && !line.contains("not_for_output") && !line.contains("private_track"));
        assert_eq!(json.as_object().unwrap().len(), 9);
        assert_eq!(json["state"], 5);
        assert_eq!(json["kind"], 9);
        assert_eq!(json["entropy_ready"], true);
        assert_eq!(json["cleanup_confirmed"], false);
        assert_eq!(json["start_completed_ms"], serde_json::json!([0,0,0,0,0]));
        let report: super::Report = serde_json::from_str(r#"{"state":5,"kind":9,"entropy_ready":true,"cleanup_confirmed":true,"start_phase":4,"start_error":4,"start_elapsed_ms":4000,"start_completed_ms":[1,4,800,0,0]}"#).unwrap();
        let json: serde_json::Value = serde_json::from_str(&super::helper_report_line(&report)).unwrap();
        assert_eq!(json["start_phase"], 4);
        assert_eq!(json["start_error"], 4);
        assert_eq!(json["start_elapsed_ms"], 4000);
        assert_eq!(json["start_completed_ms"], serde_json::json!([1,4,800,0,0]));
    }
}

#[cfg(test)]
mod readiness_tests {
    use super::*;
    #[tokio::test(flavor="current_thread")]
    async fn retired_helper_eof_is_not_a_permanently_ready_activity() {
        let (directory,mut owner)=super::tests::fixture("healthy");
        while !owner.ready {owner.poll().unwrap();if !owner.ready {owner.activity(owner.deadline).await;}}
        owner.shutdown().await.unwrap();
        assert_eq!(owner.eof,[true;2]);
        // Re-draining EOF terminates, and both closed pipes are excluded from select.
        owner.drain(false).unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(20),owner.activity(Instant::now()+Duration::from_secs(1))).await.is_err());
        drop(owner);fs::remove_dir(directory).unwrap();
    }
    #[tokio::test(flavor="current_thread")]
    async fn ready_helper_has_no_periodic_pipe_wakeup() {
        let (directory,mut owner)=super::tests::fixture("healthy");
        while !owner.ready {owner.poll().unwrap(); if !owner.ready {owner.activity(owner.deadline).await;}}
        // Consume any cached readiness edge after draining the readiness report.
        let until=Instant::now()+Duration::from_secs(1);
        let _=tokio::time::timeout(Duration::from_millis(10),owner.activity(until)).await;
        assert!(tokio::time::timeout(Duration::from_millis(120),owner.activity(until)).await.is_err());
        owner.shutdown().await.unwrap();drop(owner);fs::remove_dir(directory).unwrap();
    }
}
