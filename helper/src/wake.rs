//! Nonblocking wake pipes. Signal handlers only perform an async-signal-safe write.
use std::{io, os::fd::{AsRawFd, FromRawFd, OwnedFd}, sync::{OnceLock, atomic::{AtomicI32, Ordering}}};
pub(crate) struct Pipe(pub OwnedFd, pub OwnedFd);
impl Pipe {
    pub fn new() -> io::Result<Self> {
        let mut fds = [-1; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 { return Err(io::Error::last_os_error()); }
        Ok(unsafe { Self(OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
    }
    pub fn wake(&self) { write(self.1.as_raw_fd()); }
}
fn write(fd: i32) { if fd >= 0 { unsafe { libc::write(fd, b"W".as_ptr().cast(), 1); } } }
static SIGNAL: OnceLock<Pipe> = OnceLock::new();
static WRITER: AtomicI32 = AtomicI32::new(-1);
pub(crate) fn init() -> io::Result<()> {
    let pipe = Pipe::new()?;
    SIGNAL.set(pipe).map_err(|_| io::Error::other("wake pipe already installed"))?;
    // Publish only the retained pipe. A second init must not leave the signal
    // handler writing to the rejected (and now closed) descriptor.
    WRITER.store(SIGNAL.get().unwrap().1.as_raw_fd(), Ordering::Release);
    Ok(())
}
pub(crate) fn signal() {
    // Preserve errno for the syscall interrupted by the signal handler.
    unsafe {
        let saved=*libc::__errno_location();
        write(WRITER.load(Ordering::Relaxed));
        *libc::__errno_location()=saved;
    }
}
pub(crate) fn signal_fd() -> i32 { SIGNAL.get().map_or(-1, |p| p.0.as_raw_fd()) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_init_preserves_signal_writer() {
        init().unwrap();
        let fd=WRITER.load(Ordering::Acquire);
        assert!(init().is_err());
        assert_eq!(WRITER.load(Ordering::Acquire),fd);
        assert!(unsafe {libc::fcntl(fd,libc::F_GETFD)}>=0);
    }
    #[test]
    fn wake_is_retained_when_it_arrives_before_poll() {
        let p=Pipe::new().unwrap();p.wake();
        let mut fd=libc::pollfd{fd:p.0.as_raw_fd(),events:libc::POLLIN,revents:0};
        assert_eq!(unsafe{libc::poll(&mut fd,1,0)},1);
        let mut byte=[0u8];assert_eq!(unsafe{libc::read(fd.fd,byte.as_mut_ptr().cast(),1)},1);
        assert_eq!(unsafe{libc::poll(&mut fd,1,0)},0);
    }
}
