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
    pub min_available_bytes: u64,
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

/// Production policy: 20 MiB for stock/UI/helper bursts; at most 48 MiB of
/// live spools. Admission also checks actual MemAvailable and tmpfs capacity.
pub const RAM_LIMITS: ScratchLimits = ScratchLimits {
    max_file_bytes: 32 * 1024 * 1024,
    max_total_bytes: 48 * 1024 * 1024,
    min_available_bytes: 20 * 1024 * 1024,
};

fn mem_available(input: &str) -> io::Result<u64> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid MemAvailable");
    let mut found = None;
    for line in input.lines() {
        let mut fields = line.split_ascii_whitespace();
        if fields.next() != Some("MemAvailable:") {
            continue;
        }
        if found.is_some() {
            return Err(invalid());
        }
        let kb = fields
            .next()
            .ok_or_else(invalid)?
            .parse::<u64>()
            .map_err(|_| invalid())?;
        if fields.next() != Some("kB") || fields.next().is_some() {
            return Err(invalid());
        }
        found = Some(kb.checked_mul(1024).ok_or_else(invalid)?);
    }
    found.ok_or_else(invalid)
}

fn admit(
    limits: ScratchLimits,
    reserved: u64,
    bytes: u64,
    available: u64,
    capacity: u64,
) -> io::Result<u64> {
    if bytes == 0 || bytes > limits.max_file_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "track exceeds scratch file limit",
        ));
    }
    let next = reserved
        .checked_add(bytes)
        .filter(|n| *n <= limits.max_total_bytes)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::OutOfMemory,
                "active tracks exceed scratch budget",
            )
        })?;
    // set_len is sparse: reserve the full size of existing spools too, even if
    // none of their pages have arrived yet. Allocated pages may be charged twice;
    // this deliberately limits preload rather than risking RAM overcommit.
    if available
        .checked_sub(next)
        .is_none_or(|left| left < limits.min_available_bytes)
        || capacity < next
    {
        return Err(io::Error::from_raw_os_error(libc::ENOSPC));
    }
    Ok(next)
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
        // Only tmpfs: reject NAND, ramfs (unbounded), and pseudo filesystems.
        // Cast to u32 to avoid sign extension on MIPS o32.
        if unsafe { fs_type.assume_init() }.f_type as u32 != 0x01021994 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch requires tmpfs",
            ));
        }
        // One service owns a scratch directory, including during crash cleanup.
        if unsafe { libc::flock(directory.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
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

    /// Called once at startup, with exclusive ownership and before configure().
    /// Unlinked live spools need no recovery; only a crash between create/unlink
    /// can leave one of our named files. Never follow links or recurse.
    #[cfg(target_os = "linux")]
    pub fn cleanup_stale(&self) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        self.capacity()?;
        for entry in fs::read_dir(&self.anchored_path)? {
            let entry = entry?;
            if !entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(b"disc-audio-")
            {
                continue;
            }
            let m = fs::symlink_metadata(entry.path())?;
            if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.nlink() != 1 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "invalid stale scratch file",
                ));
            }
            fs::remove_file(entry.path())?;
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    pub fn cleanup_stale(&self) -> io::Result<()> {
        self.capacity().map(|_| ())
    }

    pub fn reserved_bytes(&self) -> u64 {
        *self.reserved.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn create(self: &Arc<Self>, bytes: u64) -> io::Result<(ScratchFile, ScratchFile)> {
        let mut reserved = self.reserved.lock().unwrap_or_else(|p| p.into_inner());
        let next = admit(
            self.limits,
            *reserved,
            bytes,
            mem_available(&fs::read_to_string("/proc/meminfo")?)?,
            self.capacity()?,
        )?;
        // O_EXCL in the pinned directory; unlink before allocating any pages.
        let temp = tempfile::Builder::new()
            .prefix("disc-audio-")
            .tempfile_in(&self.anchored_path)?;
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    fn limits() -> ScratchLimits {
        ScratchLimits {
            max_file_bytes: 32 * 1024 * 1024,
            max_total_bytes: 64 * 1024 * 1024,
            min_available_bytes: 20 * 1024 * 1024,
        }
    }

    #[test]
    fn memory_parser_and_admission() {
        const M: u64 = 1024 * 1024;
        assert_eq!(
            mem_available("MemTotal: 122880 kB\nMemAvailable: 57344 kB\n").unwrap(),
            56 * M
        );
        for input in [
            "",
            "MemFree: 100 kB",
            "MemAvailable: 1 MB",
            "MemAvailable: -1 kB",
            "MemAvailable: 18446744073709551615 kB",
            "MemAvailable: 1 kB extra",
            "MemAvailable: 1 kB\nMemAvailable: 2 kB",
        ] {
            assert!(mem_available(input).is_err());
        }
        assert_eq!(mem_available("MemAvailable: 0 kB").unwrap(), 0);
        // 20 minutes at 160 kbps, plus room for container overhead.
        assert!(admit(RAM_LIMITS, 0, 25 * M, 56 * M, 60 * M).is_ok());
        assert!(admit(RAM_LIMITS, 0, 25 * M, 45 * M, 25 * M).is_ok());
        assert!(admit(RAM_LIMITS, 0, 25 * M, 45 * M - 1, 60 * M).is_err());
        assert!(admit(RAM_LIMITS, 0, 25 * M, 56 * M, 25 * M - 1).is_err());
        assert!(admit(RAM_LIMITS, 24 * M, 24 * M, 68 * M, 60 * M).is_ok());
        assert!(admit(RAM_LIMITS, 24 * M, 24 * M, 56 * M, 60 * M).is_err());
        assert!(admit(RAM_LIMITS, 24 * M, 25 * M, u64::MAX, u64::MAX).is_err());
        assert!(admit(RAM_LIMITS, u64::MAX, 1, u64::MAX, u64::MAX).is_err());
        assert!(admit(RAM_LIMITS, 0, 0, u64::MAX, u64::MAX).is_err());
        assert!(admit(RAM_LIMITS, 0, 32 * M + 1, u64::MAX, u64::MAX).is_err());
    }

    #[test]
    fn no_disk_fallback() -> io::Result<()> {
        // The test runner uses disk-backed TMPDIR. Even ample disk capacity
        // must never turn a memory rejection into streamed NAND writes.
        let root = tempfile::tempdir()?;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        let vault = tempfile::tempdir()?;
        assert_eq!(
            ScratchSpace::open(root.path(), vault.path(), RAM_LIMITS)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        Ok(())
    }

    #[test]
    fn shared_filesystem_policy_regression() -> io::Result<()> {
        // Exercise the actual Linux tmpfs policy, without relying on host TMPDIR.
        let root = tempfile::tempdir_in("/dev/shm")?;
        let vault = root.path().join("vault");
        let scratch = root.path().join("scratch");
        for path in [&vault, &scratch] {
            fs::create_dir(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        assert_eq!(fs::metadata(&vault)?.dev(), fs::metadata(&scratch)?.dev());
        let space = ScratchSpace::open(&scratch, &vault, limits())?;
        assert_eq!(space.reserved_bytes(), 0);
        assert!(ScratchSpace::open(&scratch, &vault, limits()).is_err());
        fs::write(scratch.join("disc-audio-stale"), b"stale")?;
        fs::write(scratch.join("unrelated"), b"keep")?;
        space.cleanup_stale()?;
        assert!(!scratch.join("disc-audio-stale").exists());
        assert!(scratch.join("unrelated").exists());
        symlink(scratch.join("unrelated"), scratch.join("disc-audio-link"))?;
        assert!(space.cleanup_stale().is_err());
        assert_eq!(fs::read(scratch.join("unrelated"))?, b"keep");
        fs::remove_file(scratch.join("disc-audio-link"))?;
        // A tiny real spool exercises admission and reservation release.
        let (mut writer, mut reader) = space.create(1)?;
        assert_eq!(writer.metadata()?.nlink(), 0);
        assert_eq!(writer.write(b"ab")?, 1);
        assert_eq!(writer.write(b"b")?, 0);
        assert!(writer.seek(SeekFrom::Start(2)).is_err());
        let mut byte = [0];
        reader.read_exact(&mut byte)?;
        assert_eq!(&byte, b"a");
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
