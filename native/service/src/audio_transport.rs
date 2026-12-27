//! DSCP v2 transport. DATA is admitted only after the matching helper ACK.
//! No DAC claim, v1 fallback, PCM files, reconnect retry, or unbounded PCM queue.
use crate::managed_audio::ReadyHelper;
use std::{
    ffi::CString,
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::{Component, Path},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

pub const PCM_BYTES: usize = crate::dscp_wire::PCM_BYTES;
const HEADER: usize = crate::dscp_wire::HEADER;
pub const START: u8 = crate::dscp_wire::START;
pub const DATA: u8 = crate::dscp_wire::DATA;
pub const FLUSH: u8 = crate::dscp_wire::FLUSH;
pub const STOP: u8 = crate::dscp_wire::STOP;
pub fn header(op: u8, length: usize) -> [u8; HEADER] { crate::dscp_wire::header(op, length) }
const TIMEOUT: Duration = Duration::from_millis(750);
// Receiver initialization is distinct from steady-state packet/control exchange.
const START_TIMEOUT: Duration = Duration::from_secs(5);
fn error(kind: io::ErrorKind) -> io::Error {
    io::Error::from(kind)
}
#[derive(Default)]
struct Cancellation {
    epoch: AtomicU32,
    exhausted: AtomicBool,
    active: Mutex<Option<i32>>,
}
#[derive(Clone, Default)]
pub struct IoCancellation(Arc<Cancellation>);
impl IoCancellation {
    /// Only a currently active exchange is shut down. Idle streams can STOP normally.
    pub fn epoch(&self) -> u64 {
        u64::from(self.0.epoch.load(Ordering::SeqCst))
    }
    pub fn cancel(&self) {
        let guard = self.0.active.lock().unwrap_or_else(|e| e.into_inner());
        if self.0.epoch.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |value|value.checked_add(1)).is_err() { self.0.exhausted.store(true,Ordering::SeqCst); }
        if let Some(fd) = *guard {
            unsafe { libc::shutdown(fd, libc::SHUT_RDWR); }
        }
    }
    fn begin<'a>(&self, stream: &'a UnixStream, epoch: u64) -> io::Result<Active<'a>> {
        let mut active = self
            .0
            .active
            .lock()
            .map_err(|_| error(io::ErrorKind::Other))?;
        if self.0.exhausted.load(Ordering::SeqCst) || active.is_some() || u64::from(self.0.epoch.load(Ordering::SeqCst)) != epoch {
            return Err(error(io::ErrorKind::ConnectionAborted));
        }
        *active = Some(stream.as_raw_fd());
        Ok(Active {
            token: self.clone(),
            epoch,
            _stream: std::marker::PhantomData,
        })
    }
}
struct Active<'a> {
    _stream: std::marker::PhantomData<&'a UnixStream>,
    token: IoCancellation,
    epoch: u64,
}
impl Active<'_> {
    fn check(&self) -> io::Result<()> {
        if self.token.0.exhausted.load(Ordering::SeqCst) || u64::from(self.token.0.epoch.load(Ordering::SeqCst)) != self.epoch {
            Err(error(io::ErrorKind::ConnectionAborted))
        } else {
            Ok(())
        }
    }
}
impl Drop for Active<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.token.0.active.lock() {
            guard.take();
        }
    }
}
fn wait(stream: &UnixStream, events: i16, deadline: Instant, active: &Active) -> io::Result<()> {
    loop {
        active.check()?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| error(io::ErrorKind::TimedOut))?;
        let mut fd = libc::pollfd {
            fd: stream.as_raw_fd(),
            events,
            revents: 0,
        };
        let ms = remaining.as_millis().min(i32::MAX as u128).max(1) as i32;
        let result = unsafe { libc::poll(&mut fd, 1, ms) };
        active.check()?;
        if Instant::now() >= deadline { return Err(error(io::ErrorKind::TimedOut)); }
        if result < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if result == 0 {
            continue;
        }
        if fd.revents & events != 0 {
            return Ok(());
        }
        if fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(error(io::ErrorKind::ConnectionAborted));
        }
    }
}
// sendmsg is writev with per-call DONTWAIT/NOSIGNAL, including partial-vector writes.
fn write_frame(
    stream: &UnixStream, head: &[u8], payload: &[u8], deadline: Instant, active: &Active,
    sent: &mut bool,
) -> io::Result<()> {
    let mut parts = [head, payload];
    while !parts.iter().all(|p| p.is_empty()) {
        wait(stream, libc::POLLOUT, deadline, active)?;
        let mut vectors = parts.map(|p| libc::iovec { iov_base: p.as_ptr() as *mut _, iov_len: p.len() });
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        message.msg_iov = vectors.as_mut_ptr();
        message.msg_iovlen = vectors.len() as _;
        let n = unsafe { libc::sendmsg(stream.as_raw_fd(), &message, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) };
        if n > 0 {
            *sent = true;
            let mut consumed = n as usize;
            for part in &mut parts {
                let take = consumed.min(part.len());
                *part = &part[take..];
                consumed -= take;
            }
        } else if n == 0 { return Err(error(io::ErrorKind::WriteZero)); }
        else {
            let e = io::Error::last_os_error();
            if !matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) { return Err(e); }
        }
    }
    active.check()
}
fn read(
    stream: &UnixStream,
    mut bytes: &mut [u8],
    deadline: Instant,
    active: &Active,
) -> io::Result<()> {
    while !bytes.is_empty() {
        wait(stream, libc::POLLIN, deadline, active)?;
        let n = unsafe {
            libc::recv(
                stream.as_raw_fd(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
                libc::MSG_DONTWAIT,
            )
        };
        if n > 0 {
            bytes = &mut bytes[n as usize..];
        } else if n == 0 {
            return Err(error(io::ErrorKind::UnexpectedEof));
        } else {
            let e = io::Error::last_os_error();
            if !matches!(
                e.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ) {
                return Err(e);
            }
        }
    }
    active.check()
}
fn exchange(
    stream: &UnixStream,
    op: u8,
    payload: &[u8],
    deadline: Instant,
    active: &Active,
    sent: &mut bool,
) -> io::Result<()> {
    if payload.len() > PCM_BYTES {
        return Err(error(io::ErrorKind::InvalidInput));
    }
    write_frame(stream, &header(op, payload.len()), payload, deadline, active, sent)?;
    let mut ack = [0; HEADER];
    read(stream, &mut ack, deadline, active)?;
    if Instant::now() >= deadline { return Err(error(io::ErrorKind::TimedOut)); }
    if ack != header(op | 0x80, 0) {
        return Err(error(io::ErrorKind::InvalidData));
    }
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
// Once the supervised child accepts a stream, every exit except an
// acknowledged STOP is fatal to that helper (including cancellation).
struct Connection {
    stream: UnixStream,
    helper: Option<Arc<ReadyHelper>>,
}
impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(helper) = self.helper.take() {
            helper.revoke();
        }
    }
}

fn connect(
    path: &Path,
    token: &IoCancellation,
    deadline: Instant,
    epoch: u64,
    helper: Option<Arc<ReadyHelper>>,
) -> io::Result<Connection> {
    let (directory, name, parent) = private_parent(path)?;
    let before = socket_stat(&directory, &name)?;
    // Address through the held parent fd, then recheck original path identity after connect.
    let pinned = format!(
        "/proc/self/fd/{}/{}",
        directory.as_raw_fd(),
        name.to_str()
            .map_err(|_| error(io::ErrorKind::InvalidInput))?
    );
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as _;
    if pinned.len() >= address.sun_path.len() {
        return Err(error(io::ErrorKind::InvalidInput));
    }
    for (out, b) in address.sun_path.iter_mut().zip(pinned.bytes()) {
        *out = b as _;
    }
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut connection = Connection {
        stream: unsafe { UnixStream::from_raw_fd(fd) },
        helper: None,
    };
    let active = token.begin(&connection.stream, epoch)?;
    active.check()?;
    let result = unsafe {
        libc::connect(
            fd,
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as _,
        )
    };
    if result != 0 {
        let e = io::Error::last_os_error();
        if !matches!(
            e.raw_os_error(),
            Some(libc::EINPROGRESS) | Some(libc::EAGAIN)
        ) {
            return Err(e);
        }
        wait(&connection.stream, libc::POLLOUT, deadline, &active)?;
        let mut status: i32 = 0;
        let mut length = std::mem::size_of_val(&status) as libc::socklen_t;
        if unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                (&mut status as *mut i32).cast(),
                &mut length,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status));
        }
    }
    let mut peer: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of_val(&peer) as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut peer as *mut libc::ucred).cast(),
            &mut length,
        )
    } != 0
        || length as usize != std::mem::size_of_val(&peer)
        || peer.uid != unsafe { libc::geteuid() }
        || helper.as_ref().is_some_and(|h| peer.pid as u32 != h.pid)
    {
        return Err(error(io::ErrorKind::PermissionDenied));
    }
    connection.helper = helper;
    let (current_directory, current_name, current_parent) = private_parent(path)?;
    if !identity(&parent, &current_parent)
        || !identity(&before, &socket_stat(&directory, &name)?)
        || !identity(&before, &socket_stat(&current_directory, &current_name)?)
    {
        return Err(error(io::ErrorKind::PermissionDenied));
    }
    let bytes: i32 = 16384;
    if unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            (&bytes as *const i32).cast(),
            std::mem::size_of_val(&bytes) as _,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    active.check()?;
    drop(active);
    Ok(connection)
}
pub(crate) enum DataFailure {
    ManagedPeerGoneBeforeWrite,
    Fatal,
}

pub struct Transport {
    path: std::path::PathBuf,
    connection: Option<Connection>,
    token: IoCancellation,
}
impl Transport {
    pub fn new(path: std::path::PathBuf, token: IoCancellation) -> Self {
        Self {
            path,
            connection: None,
            token,
        }
    }
    #[cfg(any(test, feature = "qualification"))]
    pub fn start(&mut self) -> io::Result<()> {
        self.start_for(None)
    }
    pub fn start_for(&mut self, helper: Option<Arc<ReadyHelper>>) -> io::Result<()> {
        self.start_until(helper, self.token.epoch(), Instant::now() + START_TIMEOUT)
    }
    pub(crate) fn start_until(
        &mut self, helper: Option<Arc<ReadyHelper>>, epoch: u64, deadline: Instant,
    ) -> io::Result<()> {
        if self.connection.is_some() {
            return Err(error(io::ErrorKind::AlreadyExists));
        }
        let connection = connect(&self.path, &self.token, deadline, epoch, helper)?;
        let active = self.token.begin(&connection.stream, epoch)?;
        exchange(
            &connection.stream,
            START,
            &[0x44, 0xac, 0, 0, 2, 0, 1, 0],
            deadline,
            &active,
            &mut false,
        )?;
        drop(active);
        self.connection = Some(connection);
        Ok(())
    }
    pub fn is_started(&self) -> bool {
        self.connection.is_some()
    }
    pub fn send(&mut self, op: u8, payload: &[u8]) -> io::Result<()> {
        self.send_epoch(op, payload, self.token.epoch())
    }
    pub fn send_epoch(&mut self, op: u8, payload: &[u8], epoch: u64) -> io::Result<()> {
        self.send_frame(op, payload, epoch, &mut false)
    }
    /// Only ordinary, paced media can continue on a replacement. The first
    /// positive sendmsg, even of part of a header, makes this frame ineligible.
    pub(crate) fn send_media(&mut self, payload: &[u8], epoch: u64) -> Result<(), DataFailure> {
        let managed = self.connection.as_ref().is_some_and(|c| c.helper.is_some());
        let mut sent = false;
        self.send_frame(DATA, payload, epoch, &mut sent).map_err(|e| {
            if managed && !sent && epoch == self.token.epoch() && matches!(
                e.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset |
                          io::ErrorKind::NotConnected | io::ErrorKind::ConnectionAborted
            ) {
                DataFailure::ManagedPeerGoneBeforeWrite
            } else {
                DataFailure::Fatal
            }
        })
    }
    fn send_frame(&mut self, op: u8, payload: &[u8], epoch: u64, sent: &mut bool) -> io::Result<()> {
        if !matches!(op, DATA | FLUSH | STOP)
            || (op == DATA && (payload.is_empty() || payload.len() % 4 != 0))
            || (op != DATA && !payload.is_empty())
        {
            return Err(error(io::ErrorKind::InvalidInput));
        }
        let result = (|| {
            let connection = self.connection.as_ref().ok_or_else(|| error(io::ErrorKind::NotConnected))?;
            let active = self.token.begin(&connection.stream, epoch)?;
            exchange(&connection.stream, op, payload, Instant::now() + TIMEOUT, &active, sent)
        })();
        if result.is_err() {
            self.abandon();
        } else if op == STOP {
            if let Some(mut connection) = self.connection.take() {
                connection.helper.take();
            }
        }
        result
    }
    pub fn abandon(&mut self) {
        self.connection.take();
    }
}

/// Offline real Unix-socket checks. Synthetic bytes only; every owned worker joins.
#[cfg(any(test, feature = "qualification"))]
pub fn fixture_checks() -> io::Result<u32> {
    use std::{fs, io::{Read,Write}, os::unix::{fs::{DirBuilderExt,PermissionsExt},net::UnixListener}, sync::mpsc, thread};
    static SERIAL:AtomicU32=AtomicU32::new(0);
    struct Directory(std::path::PathBuf);
    impl Drop for Directory {fn drop(&mut self) {let _=fs::remove_file(self.0.join("audio.sock"));let _=fs::remove_file(self.0.join("alias.sock"));let _=fs::remove_dir(&self.0);}}
    fn receive(s:&mut UnixStream)->io::Result<(u8,Vec<u8>)> {
        s.set_read_timeout(Some(Duration::from_secs(2)))?;s.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut h=[0;HEADER];s.read_exact(&mut h)?;
        let length=u32::from_le_bytes(h[8..].try_into().unwrap()) as usize;
        if h[..5]!=*b"DSCP\x02" || h[6..8]!=[0,0] || length>PCM_BYTES {return Err(error(io::ErrorKind::InvalidData));}
        let mut bytes=vec![0;length];s.read_exact(&mut bytes)?;Ok((h[5],bytes))
    }
    let mut checks=0u32;
    for case in 0..6 {
        let directory=Directory(std::env::temp_dir().join(format!("disc-audio-fixture-{}-{}",std::process::id(),SERIAL.fetch_add(1,Ordering::SeqCst))));
        fs::DirBuilder::new().mode(0o700).create(&directory.0)?;
        let path=directory.0.join("audio.sock");let listener=UnixListener::bind(&path)?;fs::set_permissions(&path,fs::Permissions::from_mode(0o600))?;
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);let (release_tx,release_rx)=mpsc::sync_channel(1);
        let helper=thread::spawn(move ||->io::Result<()> {
            listener.set_nonblocking(true)?;
            let deadline=Instant::now()+Duration::from_secs(2);
            let mut stream=loop {match listener.accept() {Ok((s,_))=>break s,Err(e) if e.kind()==io::ErrorKind::WouldBlock=>{if Instant::now()>=deadline {return Err(error(io::ErrorKind::TimedOut));}thread::yield_now();},Err(e)=>return Err(e)}};
            let (op,payload)=receive(&mut stream)?;
            if op!=START||payload!=[0x44,0xac,0,0,2,0,1,0] {return Err(error(io::ErrorKind::InvalidData));}
            match case {
                1=>{let mut h=header(START|0x80,0);h[4]=1;stream.write_all(&h)?;return Ok(());},
                2=>{stream.write_all(&header(START|0x80,0)[..6])?;return Ok(());},
                3=>{let _=release_rx.recv_timeout(START_TIMEOUT+Duration::from_secs(1));return Ok(());},
                4=>return Ok(()),
                _=>stream.write_all(&header(START|0x80,0))?,
            }
            let (op,payload)=receive(&mut stream)?;
            if op!=DATA || payload!=vec![0x12;PCM_BYTES] {return Err(error(io::ErrorKind::InvalidData));}
            if case==5 {ready_tx.send(()).map_err(|_|error(io::ErrorKind::BrokenPipe))?;let _=release_rx.recv_timeout(Duration::from_secs(2));return Ok(());}
            stream.write_all(&header(DATA|0x80,0))?;
            if receive(&mut stream)?!=(FLUSH,vec![]) {return Err(error(io::ErrorKind::InvalidData));}stream.write_all(&header(FLUSH|0x80,0))?;
            if receive(&mut stream)?!=(STOP,vec![]) {return Err(error(io::ErrorKind::InvalidData));}stream.write_all(&header(STOP|0x80,0))?;Ok(())
        });
        let token=IoCancellation::default();let mut transport=Transport::new(path.clone(),token.clone());
        let started=Instant::now();
        let result=if case==0 {transport.start().and_then(|_|transport.send(DATA,&[0x12;PCM_BYTES])).and_then(|_|transport.send(FLUSH,&[])).and_then(|_|transport.send(STOP,&[])).map(|_|true)}
        else if case==5 {
            transport.start().and_then(|_| {
                let worker=thread::spawn(move || transport.send(DATA,&[0x12;PCM_BYTES]));
                let announced=ready_rx.recv_timeout(Duration::from_secs(2)).is_ok();let begin=Instant::now();token.cancel();
                let aborted=worker.join().map_err(|_|error(io::ErrorKind::Other))?;
                Ok(announced && aborted.is_err_and(|e|e.kind()==io::ErrorKind::ConnectionAborted) && begin.elapsed()<Duration::from_millis(500))
            })
        } else {Ok(transport.start().is_err() && (case!=3 || started.elapsed()<=START_TIMEOUT+Duration::from_millis(350)))};
        let _=release_tx.send(());
        let joined=helper.join().map_err(|_|error(io::ErrorKind::Other))?;
        let valid=result?;joined?;if !valid {return Err(error(io::ErrorKind::InvalidData));}checks+=1;
    }
    // Owned mode checks fail before connect: public socket and socket symlink.
    let directory=Directory(std::env::temp_dir().join(format!("disc-audio-fixture-{}-{}",std::process::id(),SERIAL.fetch_add(1,Ordering::SeqCst))));
    fs::DirBuilder::new().mode(0o700).create(&directory.0)?;let path=directory.0.join("audio.sock");let _listener=UnixListener::bind(&path)?;
    fs::set_permissions(&path,fs::Permissions::from_mode(0o666))?;
    if Transport::new(path.clone(),IoCancellation::default()).start().is_ok() {return Err(error(io::ErrorKind::InvalidData));}checks+=1;
    fs::set_permissions(&path,fs::Permissions::from_mode(0o600))?;let alias=directory.0.join("alias.sock");std::os::unix::fs::symlink(&path,&alias)?;
    if Transport::new(alias,IoCancellation::default()).start().is_ok() {return Err(error(io::ErrorKind::InvalidData));}checks+=1;
    fs::set_permissions(&directory.0,fs::Permissions::from_mode(0o755))?;
    if Transport::new(path,IoCancellation::default()).start().is_ok() {return Err(error(io::ErrorKind::InvalidData));}checks+=1;
    Ok(checks)
}

#[cfg(test)]
mod start_budget_tests {
    use super::*;
    use std::{fs, io::{Read, Write}, os::unix::{fs::{DirBuilderExt, PermissionsExt}, net::UnixListener}, sync::mpsc, thread};

    #[test]
    fn short_write_marks_even_an_incomplete_first_vector_as_sent() {
        // Exercise write_frame directly with oversized synthetic vectors.
        // A production DATA frame normally fits in a single kernel write.
        let oversized = vec![0; 256 * 1024];
        for first in [HEADER, oversized.len()] {
            let (stream, mut peer) = UnixStream::pair().unwrap();
            let size: libc::c_int = 4096;
            assert_eq!(unsafe {
                libc::setsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_SNDBUF,
                    (&size as *const libc::c_int).cast(), std::mem::size_of_val(&size) as _)
            }, 0);
            let token = IoCancellation::default();
            let active = token.begin(&stream, token.epoch()).unwrap();
            let mut sent = false;
            let (head, payload) = oversized.split_at(first);
            let result = write_frame(&stream, head, payload, Instant::now() + Duration::from_millis(100),
                &active, &mut sent);
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            let mut received = Vec::new();
            peer.read_to_end(&mut received).unwrap();
            assert!(result.is_err() && sent);
            assert!(received.len() > HEADER && received.len() < oversized.len());
        }
    }
    struct Directory(std::path::PathBuf);
    impl Drop for Directory { fn drop(&mut self) { let _=fs::remove_file(self.0.join("audio.sock")); let _=fs::remove_dir(&self.0); } }
    #[test]
    fn delayed_start_keeps_data_cap_and_start_cancellation() {
        for cancelled in [false, true] {
            let directory=Directory(std::env::temp_dir().join(format!("disc-start-budget-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
            fs::DirBuilder::new().mode(0o700).create(&directory.0).unwrap();
            let path=directory.0.join("audio.sock"); let listener=UnixListener::bind(&path).unwrap();
            fs::set_permissions(&path,fs::Permissions::from_mode(0o600)).unwrap();
            let (ready_tx,ready_rx)=mpsc::sync_channel(1); let (release_tx,release_rx)=mpsc::sync_channel(1);
            let helper=thread::spawn(move ||->io::Result<()> {
                listener.set_nonblocking(true)?; let end=Instant::now()+Duration::from_secs(2);
                let mut stream=loop {match listener.accept() {
                    Ok((s,_))=>break s,
                    Err(e) if e.kind()==io::ErrorKind::WouldBlock && Instant::now()<end=>thread::sleep(Duration::from_millis(2)),
                    Err(e)=>return Err(e),
                }};
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                stream.set_write_timeout(Some(Duration::from_secs(2)))?;
                let mut start=[0;20];stream.read_exact(&mut start)?;
                if start[..12]!=header(START,8) || start[12..]!=[0x44,0xac,0,0,2,0,1,0] {return Err(error(io::ErrorKind::InvalidData));}
                if cancelled {let _=ready_tx.send(());let _=release_rx.recv_timeout(Duration::from_secs(2));return Ok(());}
                thread::sleep(Duration::from_millis(900));stream.write_all(&header(START|0x80,0))?;
                let mut data=[0;16];stream.read_exact(&mut data)?;
                if data[..12]!=header(DATA,4) {return Err(error(io::ErrorKind::InvalidData));}
                thread::sleep(Duration::from_millis(900));let _=stream.write_all(&header(DATA|0x80,0));Ok(())
            });
            let token=IoCancellation::default();let mut transport=Transport::new(path,token.clone());
            let result=if cancelled {
                let worker=thread::spawn(move ||transport.start());
                let ready=ready_rx.recv_timeout(Duration::from_secs(2)).is_ok();
                let began=Instant::now();token.cancel();
                let value=worker.join().unwrap();
                ready && value.is_err_and(|e|e.kind()==io::ErrorKind::ConnectionAborted) && began.elapsed()<Duration::from_millis(500)
            } else {
                let began=Instant::now();let started=transport.start();let elapsed=began.elapsed();
                let began=Instant::now();let sent=transport.send(DATA,&[0;4]);
                started.is_ok() && elapsed>=Duration::from_millis(850) && elapsed<START_TIMEOUT
                    && sent.is_err_and(|e|e.kind()==io::ErrorKind::TimedOut) && began.elapsed()<Duration::from_millis(1100)
            };
            let _=release_tx.send(());let joined=helper.join().unwrap();
            assert!(result);joined.unwrap();
        }
    }
}
