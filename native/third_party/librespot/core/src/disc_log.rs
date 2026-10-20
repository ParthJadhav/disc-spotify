//! Bounded, non-panicking diagnostics. A stalled reader must never stall Tokio.
use std::{fmt::{self, Write as _}, sync::atomic::{AtomicU32, Ordering}};

pub static DROPPED: AtomicU32 = AtomicU32::new(0);
const LINE_BYTES: usize = 4096; // Linux PIPE_BUF: one atomic write per batch.

struct Line { bytes: [u8; LINE_BYTES], used: usize, truncated: bool }
impl Line {
    fn new() -> Self { Self {bytes:[0; LINE_BYTES],used:0,truncated:false} }
    fn truncate(&mut self, bytes: usize) {
        let text = std::str::from_utf8(&self.bytes[..self.used]).unwrap_or("");
        self.used = text.char_indices().map(|(index,_)| index).take_while(|&i| i<=bytes)
            .last().unwrap_or(0);
        if text.len()<=bytes { self.used=text.len(); }
    }
}
impl fmt::Write for Line {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if self.truncated { return Ok(()); }
        let mut size = value.len().min(LINE_BYTES-1-self.used);
        while !value.is_char_boundary(size) {size-=1;}
        self.bytes[self.used..self.used+size].copy_from_slice(&value.as_bytes()[..size]);
        self.used+=size;
        self.truncated=size<value.len();
        Ok(())
    }
}

pub fn write_line(fd: libc::c_int, args: fmt::Arguments<'_>) {
    let mut line=Line::new();
    if line.write_fmt(args).is_err() {
        DROPPED.fetch_add(1,Ordering::Relaxed);
        return;
    }
    if line.truncated {
        // Preserve S99's first 2,048 characters, also respecting PIPE_BUF for UTF-8.
        let end=std::str::from_utf8(&line.bytes[..line.used]).unwrap_or("")
            .char_indices().nth(2048).map_or(line.used,|(index,_)|index);
        line.truncate(end);
    }
    let dropped=DROPPED.swap(0,Ordering::Relaxed);
    let mut batch=Line::new();
    if dropped!=0 {
        let _=writeln!(batch,"{{\"event\":\"disc_log_dropped_v1\",\"count\":{dropped}}}");
    }
    line.truncate(LINE_BYTES-1-batch.used);
    batch.bytes[batch.used..batch.used+line.used].copy_from_slice(&line.bytes[..line.used]);
    batch.used+=line.used;
    batch.bytes[batch.used]=b'\n';batch.used+=1;
    if !write_nonblocking(fd,&batch.bytes[..batch.used]) {
        DROPPED.fetch_add(dropped.wrapping_add(1),Ordering::Relaxed);
    }
}

fn write_nonblocking(fd: libc::c_int, bytes: &[u8]) -> bool {
    // Sockets cannot be reopened through procfs. Per-call flags preserve the
    // supervisor's descriptor flags, including when /proc is unavailable.
    let sent=unsafe {libc::send(fd,bytes.as_ptr().cast(),bytes.len(),libc::MSG_DONTWAIT|libc::MSG_NOSIGNAL)};
    if sent>=0 {return sent==bytes.len() as isize;}
    if std::io::Error::last_os_error().raw_os_error()!=Some(libc::ENOTSOCK) {return false;}
    // dup/fcntl would change the supervisor's shared open file description too.
    // Linux procfs open creates a separate description; O_NONBLOCK applies only
    // here. O_APPEND also preserves earlier output when stdout is a regular file.
    // Reopen for each batch so fixture/launcher fd replacement remains safe.
    let Ok(path)=std::ffi::CString::new(format!("/proc/self/fd/{fd}")) else {return false;};
    unsafe {
        let output=libc::open(path.as_ptr(),libc::O_WRONLY|libc::O_NONBLOCK|libc::O_CLOEXEC|libc::O_APPEND);
        if output<0 {return write_existing_nonblocking(fd,bytes);}
        let written=libc::write(output,bytes.as_ptr().cast(),bytes.len());
        libc::close(output);
        written==bytes.len() as isize
    }
}

fn write_existing_nonblocking(fd:libc::c_int,bytes:&[u8])->bool {
    // Without procfs a blocking pipe cannot safely be made nonblocking without
    // modifying its shared open-file description. Already nonblocking outputs
    // remain usable; never trade an omitted diagnostic for a stuck event loop.
    unsafe {
        let flags=libc::fcntl(fd,libc::F_GETFL);
        if flags<0 || flags&libc::O_NONBLOCK==0 {return false;}
        libc::write(fd,bytes.as_ptr().cast(),bytes.len())==bytes.len() as isize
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

#[cfg(all(test,target_os="linux"))]
mod tests {
    use super::*;
    use std::{io::Read, os::fd::{AsRawFd, FromRawFd, OwnedFd}};
    static LOCK:std::sync::Mutex<()>=std::sync::Mutex::new(());

    #[test]
    fn sockets_and_proc_less_nonblocking_outputs_preserve_flags_and_do_not_stall() {
        let _guard=LOCK.lock().unwrap();DROPPED.store(0,Ordering::Relaxed);
        let (mut reader,writer)=std::os::unix::net::UnixStream::pair().unwrap();
        let fd=writer.as_raw_fd();let flags=unsafe {libc::fcntl(fd,libc::F_GETFL)};
        write_line(fd,format_args!("socket"));
        let mut line=[0;7];reader.read_exact(&mut line).unwrap();assert_eq!(&line,b"socket\n");
        while write_nonblocking(fd,&[b'x';LINE_BYTES]) {}
        assert_eq!(unsafe {libc::fcntl(fd,libc::F_GETFL)},flags);
        drop(reader);assert!(!write_nonblocking(fd,b"closed\n"));
        let (mut reader,writer)=pipe();let fd=writer.as_raw_fd();
        assert!(!write_existing_nonblocking(fd,b"blocking"));
        assert_eq!(unsafe {libc::fcntl(fd,libc::F_SETFL,libc::O_NONBLOCK)},0);
        assert!(write_existing_nonblocking(fd,b"fallback\n"));
        let mut line=[0;9];reader.read_exact(&mut line).unwrap();assert_eq!(&line,b"fallback\n");
        while write_existing_nonblocking(fd,&[b'x';LINE_BYTES]) {}
        assert_ne!(unsafe {libc::fcntl(fd,libc::F_GETFL)}&libc::O_NONBLOCK,0);
    }

    fn pipe()->(std::fs::File,OwnedFd) {
        let mut fds=[-1;2];
        assert_eq!(unsafe {libc::pipe(fds.as_mut_ptr())},0);
        unsafe {(std::fs::File::from_raw_fd(fds[0]),OwnedFd::from_raw_fd(fds[1]))}
    }
    #[test]
    fn full_and_closed_pipes_report_drops_without_changing_shared_flags() {
        let _guard=LOCK.lock().unwrap();DROPPED.store(0,Ordering::Relaxed);
        let (mut read,write)=pipe();let fd=write.as_raw_fd();
        let flags=unsafe {libc::fcntl(fd,libc::F_GETFL)};
        assert_eq!(flags&libc::O_NONBLOCK,0);
        let mut filled=0;
        while write_nonblocking(fd,&[b'x';LINE_BYTES]) {filled+=LINE_BYTES;}
        write_line(fd,format_args!("full"));
        assert_eq!(DROPPED.load(Ordering::Relaxed),1);
        assert_eq!(unsafe {libc::fcntl(fd,libc::F_GETFL)},flags);
        read.read_exact(&mut vec![0;filled]).unwrap();
        write_line(fd,format_args!("recovered"));
        let expected=b"{\"event\":\"disc_log_dropped_v1\",\"count\":1}\nrecovered\n";
        let mut bytes=vec![0;expected.len()];read.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes,expected);assert_eq!(DROPPED.load(Ordering::Relaxed),0);
        drop(read);write_line(fd,format_args!("closed"));
        assert_eq!(DROPPED.load(Ordering::Relaxed),1);
        assert_eq!(unsafe {libc::fcntl(fd,libc::F_GETFL)},flags);
        DROPPED.store(0,Ordering::Relaxed);
    }

    #[test]
    fn oversized_lines_truncate_at_utf8_boundaries_and_keep_following_lines() {
        let _guard=LOCK.lock().unwrap();DROPPED.store(0,Ordering::Relaxed);
        for (value,expected) in [("x".repeat(LINE_BYTES),"x".repeat(2048)),
            ("é".repeat(LINE_BYTES),"é".repeat(2047)),
            ("🙂".repeat(LINE_BYTES),"🙂".repeat(1023))] {
            let (mut read,write)=pipe();
            write_line(write.as_raw_fd(),format_args!("{value}"));
            write_line(write.as_raw_fd(),format_args!("hello {}",42));
            drop(write);let mut bytes=String::new();read.read_to_string(&mut bytes).unwrap();
            assert_eq!(bytes,format!("{expected}\nhello 42\n"));
            assert_eq!(DROPPED.load(Ordering::Relaxed),0);
        }
    }
}
