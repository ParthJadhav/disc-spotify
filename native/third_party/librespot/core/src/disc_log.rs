//! Bounded, non-panicking diagnostics. A stalled reader must never stall Tokio.
use std::{fmt::{self, Write as _}, sync::atomic::{AtomicU32, Ordering}};

pub static DROPPED: AtomicU32 = AtomicU32::new(0);
const LINE_BYTES: usize = 4096; // Linux PIPE_BUF: one atomic write per line.

struct Line { bytes: [u8; LINE_BYTES], used: usize }
impl fmt::Write for Line {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if value.len() > LINE_BYTES - self.used { return Err(fmt::Error); }
        self.bytes[self.used..self.used + value.len()].copy_from_slice(value.as_bytes());
        self.used += value.len();
        Ok(())
    }
}

pub fn write_line(fd: libc::c_int, args: fmt::Arguments<'_>) {
    let mut line = Line { bytes: [0; LINE_BYTES], used: 0 };
    let complete = line.write_fmt(args).and_then(|()| line.write_char('\n')).is_ok();
    if !complete || !write_nonblocking(fd, &line.bytes[..line.used]) {
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
}

fn write_nonblocking(fd: libc::c_int, bytes: &[u8]) -> bool {
    // Configure before *every* write: fixture/launcher fd replacement cannot
    // accidentally inherit a cached "configured" flag. Never fall back to a
    // blocking write when fcntl fails. Raw write avoids stdio locks and EPIPE panics.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || (flags & libc::O_NONBLOCK == 0 &&
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0) { return false; }
        libc::write(fd, bytes.as_ptr().cast(), bytes.len()) == bytes.len() as isize
    }
}

#[macro_export]
macro_rules! disc_println {
    ($($arg:tt)*) => { $crate::disc_log::write_line(1, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! disc_eprintln {
    ($($arg:tt)*) => { $crate::disc_log::write_line(2, format_args!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, os::fd::{AsRawFd, FromRawFd, OwnedFd}};

    #[test]
    fn full_and_closed_pipes_drop_without_blocking_or_panicking() {
        let mut fds = [-1; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        let fd = write.as_raw_fd();
        while write_nonblocking(fd, &[b'x'; LINE_BYTES]) {}
        let before = DROPPED.load(Ordering::Relaxed);
        write_line(fd, format_args!("full"));
        assert_eq!(DROPPED.load(Ordering::Relaxed), before + 1);
        drop(read);
        write_line(fd, format_args!("closed"));
        assert_eq!(DROPPED.load(Ordering::Relaxed), before + 2);
    }

    #[test]
    fn lines_are_bounded_and_successful_lines_stay_complete() {
        let (mut read, write) = std::os::unix::net::UnixStream::pair().unwrap();
        write_line(write.as_raw_fd(), format_args!("{}", "x".repeat(LINE_BYTES)));
        write_line(write.as_raw_fd(), format_args!("hello {}", 42));
        let mut bytes = [0; 9];
        read.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"hello 42\n");
    }
}
