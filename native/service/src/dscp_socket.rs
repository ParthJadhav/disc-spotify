//! Filesystem checks shared by the service and its audio helper.
//! Both hold the parent open while they verify the socket and its original name.
use std::{
    ffi::{CStr, CString},
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::ffi::OsStrExt,
    },
    path::{Component, Path},
};

const DIRECTORY_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

pub(super) fn stat_fd(fd: RawFd) -> io::Result<libc::stat> {
    let mut s = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut s) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(s)
}

/// Open an absolute path one component at a time without following symlinks.
/// The final directory must belong to this user and have mode 0700.
pub(super) fn private_parent(path: &Path) -> io::Result<(File, CString, libc::stat)> {
    let mut components = path.components().peekable();
    if components.next() != Some(Component::RootDir) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let fd = unsafe { libc::open(c"/".as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut directory = unsafe { File::from_raw_fd(fd) };
    loop {
        let Some(Component::Normal(name)) = components.next() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let name = CString::new(name.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        if components.peek().is_none() {
            let s = stat_fd(directory.as_raw_fd())?;
            if s.st_uid != unsafe { libc::geteuid() } || s.st_mode & 0o7777 != 0o700 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            return Ok((directory, name, s));
        }
        let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), DIRECTORY_FLAGS) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        directory = unsafe { File::from_raw_fd(fd) };
    }
}

/// Read the directory entry itself, including during bind before chmod.
pub(super) fn stat_at(directory: &File, name: &CStr) -> io::Result<libc::stat> {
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
    Ok(s)
}

/// A prepared DSCP socket belongs to this user and has mode 0600.
pub(super) fn socket_stat(directory: &File, name: &CStr) -> io::Result<libc::stat> {
    let s = stat_at(directory, name)?;
    if s.st_mode & libc::S_IFMT != libc::S_IFSOCK
        || s.st_uid != unsafe { libc::geteuid() }
        || s.st_mode & 0o7777 != 0o600
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(s)
}

pub(super) fn identity(a: &libc::stat, b: &libc::stat) -> bool {
    a.st_dev == b.st_dev && a.st_ino == b.st_ino && a.st_uid == b.st_uid && a.st_mode == b.st_mode
}
