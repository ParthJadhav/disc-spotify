//! DISC scratch policy: pinned directory, bounded reservations, unlinked files.
//! The normal upstream path remains available when this policy is not configured.
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use tempfile::NamedTempFile;

static SPACE: OnceLock<Arc<ScratchSpace>> = OnceLock::new();

#[derive(Clone, Copy, Debug)]
pub struct ScratchLimits {
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub min_free_bytes: u64,
}

fn file_size_fits(bytes: u64, max_file_bytes: u64) -> io::Result<bool> {
    if bytes == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "track size must be nonzero",
        ));
    }
    Ok(bytes <= max_file_bytes)
}

pub struct ScratchSpace {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    directory: File,
    anchored_path: PathBuf,
    limits: ScratchLimits,
    reserved: Mutex<u64>,
}

struct Reservation {
    space: Arc<ScratchSpace>,
    bytes: u64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut reserved = self
            .space
            .reserved
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        *reserved -= self.bytes;
    }
}

// Field order is deliberate: close the inode before releasing its reservation.
pub struct ScratchFile {
    file: File,
    size: u64,
    _reservation: Option<Arc<Reservation>>,
}

impl ScratchSpace {
    #[cfg(target_os = "linux")]
    pub fn open(
        directory: &Path,
        state_dir: &Path,
        limits: ScratchLimits,
    ) -> io::Result<Arc<Self>> {
        use std::fs::OpenOptions;
        use std::os::unix::{
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawFd,
        };
        if limits.max_file_bytes == 0
            || limits.max_file_bytes > limits.max_total_bytes
            || limits.max_file_bytes > usize::MAX as u64
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid scratch limits",
            ));
        }
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(directory)?;
        let metadata = directory.metadata()?;
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "scratch directory must be owned and private (0700)",
            ));
        }
        // Private sibling directories may share userdata. They must not name
        // the same directory, including a credential path alias to scratch.
        let state_metadata = fs::metadata(state_dir)?;
        if (metadata.dev(), metadata.ino()) == (state_metadata.dev(), state_metadata.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch must be a distinct directory from credentials",
            ));
        }
        let mut fs_type = std::mem::MaybeUninit::<libc::statfs>::uninit();
        if unsafe { libc::fstatfs(directory.as_raw_fd(), fs_type.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // Keep audio on a non-RAM filesystem; private userdata siblings are
        // permitted, with the unchanged reservations and free-space floor below.
        // Linux filesystem magic is a 32-bit bit pattern; avoid sign extension
        // of high-bit magic values (RAMFS) on MIPS o32.
        let fs_type = unsafe { fs_type.assume_init() }.f_type as u32;
        if matches!(
            fs_type,
            0x01021994 | 0x858458f6 | 0x9fa0 | 0x62656572 | 0x1cd1
        ) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch cannot use RAM or a pseudo filesystem",
            ));
        }
        let anchored_path = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
        let space = Arc::new(Self {
            directory,
            anchored_path,
            limits,
            reserved: Mutex::new(0),
        });
        space.capacity()?;
        Ok(space)
    }

    #[cfg(not(target_os = "linux"))]
    pub fn open(
        _directory: &Path,
        _state_dir: &Path,
        _limits: ScratchLimits,
    ) -> io::Result<Arc<Self>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "DISC scratch policy requires Linux",
        ))
    }

    #[cfg(target_os = "linux")]
    fn capacity(&self) -> io::Result<u64> {
        use std::os::unix::{fs::MetadataExt, io::AsRawFd};
        // A removed mount/directory must fail rather than resolve the original
        // pathname on whatever filesystem now lies underneath it.
        let metadata = self.directory.metadata()?;
        if metadata.nlink() == 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "scratch directory was removed",
            ));
        }
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "scratch directory is no longer owned and private",
            ));
        }
        let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        if unsafe { libc::fstatvfs(self.directory.as_raw_fd(), stats.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let stats = unsafe { stats.assume_init() };
        if stats.f_flag & libc::ST_RDONLY as libc::c_ulong != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "scratch filesystem is read-only",
            ));
        }
        (stats.f_bavail as u64)
            .checked_mul(stats.f_frsize as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "scratch capacity overflow"))
    }

    #[cfg(not(target_os = "linux"))]
    fn capacity(&self) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "DISC scratch policy requires Linux",
        ))
    }

    pub fn reserved_bytes(&self) -> u64 {
        *self.reserved.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn create(self: &Arc<Self>, bytes: u64) -> io::Result<(ScratchFile, ScratchFile)> {
        let mut reserved = self.reserved.lock().unwrap_or_else(|p| p.into_inner());
        if bytes == 0 || bytes > self.limits.max_file_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "track exceeds scratch file limit",
            ));
        }
        let next = reserved
            .checked_add(bytes)
            .filter(|n| *n <= self.limits.max_total_bytes)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "active tracks exceed scratch budget",
                )
            })?;
        let required = next
            .checked_add(self.limits.min_free_bytes)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "scratch budget overflow")
            })?;
        if self.capacity()? < required {
            return Err(io::Error::from_raw_os_error(libc::ENOSPC));
        }
        // tempfile uses O_EXCL. This path is anchored to the open directory, so
        // removal or substitution of a mount path cannot redirect file creation.
        let temp = NamedTempFile::new_in(&self.anchored_path)?;
        let reader = temp.reopen()?; // independent open-file description, not dup()
        let writer = temp.into_file(); // unlink before any file-size allocation
        writer.set_len(bytes)?;
        *reserved = next;
        drop(reserved);
        let reservation = Arc::new(Reservation {
            space: self.clone(),
            bytes,
        });
        Ok((
            ScratchFile {
                file: writer,
                size: bytes,
                _reservation: Some(reservation.clone()),
            },
            ScratchFile {
                file: reader,
                size: bytes,
                _reservation: Some(reservation),
            },
        ))
    }
}

pub fn configure(space: Arc<ScratchSpace>) -> io::Result<()> {
    SPACE.set(space).map_err(|_| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "audio scratch is already configured",
        )
    })
}

/// Check only the configured per-file limit, without reserving space or doing I/O.
/// Aggregate reservations and free capacity are checked when the spool is created,
/// after the previous track can release its reservation.
pub fn audio_file_size_fits(bytes: u64) -> io::Result<bool> {
    let space = SPACE.get().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotConnected, "audio scratch is not configured")
    })?;
    file_size_fits(bytes, space.limits.max_file_bytes)
}

pub(crate) fn create_audio_spool(
    bytes: u64,
    default_dir: &Path,
) -> io::Result<(ScratchFile, ScratchFile)> {
    if let Some(space) = SPACE.get() {
        return space.create(bytes);
    }
    let temp = NamedTempFile::new_in(default_dir)?;
    let reader = temp.reopen()?;
    let writer = temp.into_file();
    writer.set_len(bytes)?;
    Ok((
        ScratchFile {
            file: writer,
            size: bytes,
            _reservation: None,
        },
        ScratchFile {
            file: reader,
            size: bytes,
            _reservation: None,
        },
    ))
}

impl ScratchFile {
    pub fn metadata(&self) -> io::Result<fs::Metadata> {
        self.file.metadata()
    }
}
impl Read for ScratchFile {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.file.read(bytes)
    }
}
impl Write for ScratchFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let remaining = self.size.saturating_sub(self.file.stream_position()?);
        let count = bytes.len().min(remaining as usize);
        self.file.write(&bytes[..count])
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
impl Seek for ScratchFile {
    fn seek(&mut self, offset: SeekFrom) -> io::Result<u64> {
        let target = match offset {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.size.checked_add_signed(n),
            SeekFrom::Current(n) => self.file.stream_position()?.checked_add_signed(n),
        }
        .filter(|n| *n <= self.size)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "scratch seek outside track"))?;
        self.file.seek(SeekFrom::Start(target))
    }
}

#[cfg(test)]
mod file_size_admission_tests {
    use super::*;

    #[test]
    fn configured_file_limit_boundary() {
        let max_file_bytes = 32 * 1024 * 1024;
        assert!(file_size_fits(1, max_file_bytes).unwrap());
        assert!(file_size_fits(max_file_bytes, max_file_bytes).unwrap());
        assert!(!file_size_fits(max_file_bytes + 1, max_file_bytes).unwrap());
        assert!(!file_size_fits(u64::MAX, max_file_bytes).unwrap());
    }

    #[test]
    fn zero_size_is_an_error() {
        assert_eq!(
            file_size_fits(0, 32 * 1024 * 1024).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn unconfigured_policy_is_an_error() {
        assert_eq!(
            audio_file_size_fits(1).unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    fn limits() -> ScratchLimits {
        ScratchLimits {
            max_file_bytes: 32 * 1024 * 1024,
            max_total_bytes: 64 * 1024 * 1024,
            min_free_bytes: 32 * 1024 * 1024,
        }
    }

    #[test]
    fn shared_filesystem_policy_regression() -> io::Result<()> {
        // ROOT sets TMPDIR to owned disk-backed Linux scratch. A RAM-backed
        // directory must fail open(), never silently skip this regression.
        let root = tempfile::tempdir()?;
        let vault = root.path().join("vault");
        let scratch = root.path().join("scratch");
        for path in [&vault, &scratch] {
            fs::create_dir(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        assert_eq!(fs::metadata(&vault)?.dev(), fs::metadata(&scratch)?.dev());
        let space = ScratchSpace::open(&scratch, &vault, limits())?;
        assert_eq!(space.reserved_bytes(), 0);
        // A tiny real spool exercises the unchanged 32 MiB free-space floor.
        // Insufficient space fails this regression rather than skipping it.
        let (writer, reader) = space.create(1)?;
        assert_eq!(space.reserved_bytes(), 1);
        drop(writer);
        drop(reader);
        assert_eq!(space.reserved_bytes(), 0);
        drop(space);

        assert_eq!(
            ScratchSpace::open(&scratch, &scratch, limits())
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::InvalidInput)
        );
        let alias = root.path().join("credential-alias");
        symlink(&scratch, &alias)?;
        assert_eq!(
            ScratchSpace::open(&scratch, &alias, limits())
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::InvalidInput)
        );

        fs::set_permissions(&scratch, fs::Permissions::from_mode(0o755))?;
        assert_eq!(
            ScratchSpace::open(&scratch, &vault, limits())
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );
        fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700))?;
        let link = root.path().join("scratch-link");
        symlink(&scratch, &link)?;
        assert!(ScratchSpace::open(&link, &vault, limits()).is_err());
        assert!(ScratchSpace::open(&scratch, &root.path().join("missing"), limits()).is_err());
        Ok(())
    }
}
