//! The catalog socket the UI connects to: bound private to this user in a 0700 directory, removed again only if it is
//! still the socket this process bound, and serving only peers running as the same user.
use crate::{Failure, Result};
use std::{
    fs,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
};
use tokio::net::{UnixListener, UnixStream};

pub(crate) fn peer(stream: &UnixStream) -> bool {
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        ) == 0
            && length as usize == std::mem::size_of::<libc::ucred>()
            && credentials.uid == libc::geteuid()
    }
}

pub(crate) struct SocketOwner {
    pub(crate) listener: UnixListener,
    dev: u64,
    ino: u64,
    path: std::path::PathBuf,
}
impl SocketOwner {
    pub(crate) fn bind() -> Result<Self> {
        let path = crate::service_config::catalog_socket().to_path_buf();
        let directory =
            fs::symlink_metadata(path.parent().ok_or_else(|| Failure::new("resident", 3))?)
                .map_err(|_| Failure::new("resident", 13))?;
        if !directory.file_type().is_dir()
            || directory.uid() != unsafe { libc::geteuid() }
            || directory.mode() & 0o7777 != 0o700
        {
            return Err(Failure::new("resident", 7));
        }
        let listener = UnixListener::bind(&path).map_err(|_| Failure::new("resident", 13))?;
        let metadata = fs::symlink_metadata(&path).map_err(|_| Failure::new("resident", 13))?;
        let owner = Self {
            listener,
            dev: metadata.dev(),
            ino: metadata.ino(),
            path,
        };
        fs::set_permissions(&owner.path, fs::Permissions::from_mode(0o600))
            .map_err(|_| Failure::new("resident", 13))?;
        Ok(owner)
    }
}
impl Drop for SocketOwner {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.path) {
            if metadata.dev() == self.dev && metadata.ino() == self.ino {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}
