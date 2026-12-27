//! Explicit persistent policy. Installing this policy never changes qualification defaults.
use crate::{Failure, Result};
#[cfg(any(test, feature = "qualification"))]
use std::os::unix::fs::PermissionsExt;
use std::{
    fs::{self, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};

#[derive(Clone)]
pub(crate) struct Settings {
    pub state_dir: PathBuf,
    pub vault_dir: PathBuf,
    pub scratch_dir: PathBuf,
    pub catalog_socket: PathBuf,
    pub audio_socket: PathBuf,
    pub audio_helper: PathBuf,
    pub manage_audio_helper: bool,
    pub discard_audio: bool,
    pub persistent: bool,
}
impl Default for Settings {
    fn default() -> Self {
        let state_dir = PathBuf::from("/usr/data/disc-spotify");
        Self {
            vault_dir: state_dir.join("vault"),
            scratch_dir: "/run/disc-spotify/scratch".into(),
            catalog_socket: state_dir.join("catalog.sock"),
            audio_socket: state_dir.join("audio.sock"),
            state_dir,
            audio_helper: "/opt/diskos/bin/disc-audio".into(),
            manage_audio_helper: false,
            discard_audio: false,
            persistent: true,
        }
    }
}
static SETTINGS: OnceLock<Settings> = OnceLock::new();
pub(crate) fn settings() -> Option<&'static Settings> {
    SETTINGS.get()
}
pub(crate) fn vault_dir() -> &'static Path {
    settings().map_or(Path::new("/vault"), |s| s.vault_dir.as_path())
}
pub(crate) fn scratch_dir() -> &'static Path {
    settings().map_or(Path::new("/scratch"), |s| s.scratch_dir.as_path())
}
pub(crate) fn catalog_socket() -> &'static Path {
    settings().map_or(Path::new("/private/catalog.sock"), |s| {
        s.catalog_socket.as_path()
    })
}
pub(crate) fn persistent() -> bool {
    settings().is_some_and(|s| s.persistent)
}
pub(crate) fn install(value: Settings) -> Result<()> {
    value.validate()?;
    value.validate_storage()?;
    SETTINGS.set(value).map_err(|_| bad(3))
}
fn bad(kind: i32) -> Failure {
    Failure::new("service_config", kind)
}

fn clean(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path.as_os_str().as_encoded_bytes().contains(&0)
        || path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::CurDir | Component::Prefix(_)
            )
        })
    {
        return Err(bad(3));
    }
    // Require a canonical lexical representation as well as absolute components.
    let rebuilt: PathBuf = path.components().collect();
    if rebuilt.as_os_str() != path.as_os_str() {
        return Err(bad(3));
    }
    Ok(())
}
fn no_symlinks(path: &Path, leaf_may_be_absent: bool) -> Result<()> {
    clean(path)?;
    let mut partial = PathBuf::new();
    for part in path.components() {
        partial.push(part);
        match fs::symlink_metadata(&partial) {
            Ok(m) if !m.file_type().is_symlink() => {}
            Err(e)
                if leaf_may_be_absent
                    && partial == path
                    && e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(bad(7)),
        }
    }
    Ok(())
}
fn owned_private_directory(is_dir: bool, uid: u32, mode: u32) -> bool {
    is_dir && uid == unsafe { libc::geteuid() } && mode & 0o7777 == 0o700
}
fn directory(path: &Path) -> Result<(u64, u64)> {
    no_symlinks(path, false)?;
    let fd = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| bad(13))?;
    let m = fd.metadata().map_err(|_| bad(13))?;
    let current = fs::symlink_metadata(path).map_err(|_| bad(13))?;
    if !owned_private_directory(m.is_dir(), m.uid(), m.mode())
        || (m.dev(), m.ino()) != (current.dev(), current.ino())
    {
        return Err(bad(7));
    }
    Ok((m.dev(), m.ino()))
}
// Only the shipping path is auto-created. Each component is opened relative
// to a pinned, no-follow parent, with owner/mode/tmpfs checks before descent.
pub(crate) fn create_default_scratch(path: &Path) -> Result<()> {
    if path != Path::new("/run/disc-spotify/scratch") { return Ok(()); }
    create_ram_children(Path::new("/run"))
}
fn create_ram_children(root: &Path) -> Result<()> {
    use std::os::fd::FromRawFd;
    no_symlinks(root, false)?;
    let mut parent = OpenOptions::new().read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root).map_err(|_| bad(13))?;
    let m = parent.metadata().map_err(|_| bad(13))?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o022 != 0
        || unsafe { libc::fstatfs(parent.as_raw_fd(), stat.as_mut_ptr()) } != 0
        || unsafe { stat.assume_init() }.f_type as u32 != 0x01021994 { return Err(bad(7)); }
    for name in [c"disc-spotify", c"scratch"] {
        if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0
            && std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) { return Err(bad(13)); }
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 { return Err(bad(13)); }
        parent = unsafe { std::fs::File::from_raw_fd(fd) };
        let m = parent.metadata().map_err(|_| bad(13))?;
        if !owned_private_directory(m.is_dir(), m.uid(), m.mode()) { return Err(bad(7)); }
        if unsafe { libc::fstatfs(parent.as_raw_fd(), stat.as_mut_ptr()) } != 0
            || unsafe { stat.assume_init() }.f_type as u32 != 0x01021994 { return Err(bad(7)); }
    }
    Ok(())
}

impl Settings {
    pub(crate) fn validate_storage(&self) -> Result<()> {
        // Opening/validating a ScratchSpace does not create any scratch file or
        // install global state. Compare against actual credential storage.
        let _ = librespot_audio::scratch::ScratchSpace::validate(
            &self.scratch_dir,
            &self.vault_dir,
            librespot_audio::scratch::RAM_LIMITS, false,
        )
        .map_err(|_| Failure::new("scratch", 9))?;
        Ok(())
    }
    pub(crate) fn parse(args: impl Iterator<Item = String>) -> Result<Self> {
        let mut value = Self::default();
        let mut args = args;
        let mut seen = std::collections::HashSet::new();
        while let Some(flag) = args.next() {
            if !seen.insert(flag.clone()) {
                return Err(bad(3));
            }
            if flag == "--manage-audio-helper" {
                value.manage_audio_helper = true;
                continue;
            }
            if flag == "--simulation-discard" {
                value.discard_audio = true;
                continue;
            }
            let path = PathBuf::from(args.next().ok_or_else(|| bad(3))?);
            match flag.as_str() {
                "--state-dir" => value.state_dir = path,
                "--vault-dir" => value.vault_dir = path,
                "--scratch-dir" => value.scratch_dir = path,
                "--catalog-socket" => value.catalog_socket = path,
                "--audio-socket" => value.audio_socket = path,
                "--audio-helper" => value.audio_helper = path,
                _ => return Err(bad(3)),
            }
        }
        if value.manage_audio_helper && value.discard_audio {
            return Err(bad(3));
        }
        Ok(value)
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if !self.persistent || (self.manage_audio_helper && self.discard_audio) {
            return Err(bad(3));
        }
        let paths = [
            &self.state_dir,
            &self.vault_dir,
            &self.scratch_dir,
            &self.catalog_socket,
            &self.audio_socket,
            &self.audio_helper,
        ];
        for p in paths {
            clean(p)?;
        }
        for (i, p) in paths.iter().enumerate() {
            if paths[i + 1..].contains(p) {
                return Err(bad(3));
            }
        }
        if self.vault_dir.parent() != Some(self.state_dir.as_path())
            || self.catalog_socket.parent() != Some(self.state_dir.as_path())
            || self.audio_socket.parent() != Some(self.state_dir.as_path())
        {
            return Err(bad(3));
        }
        let ids = [
            directory(&self.state_dir)?,
            directory(&self.vault_dir)?,
            directory(&self.scratch_dir)?,
        ];
        if ids[0] == ids[1] || ids[0] == ids[2] || ids[1] == ids[2] {
            return Err(bad(7));
        }
        for p in [&self.catalog_socket, &self.audio_socket] {
            if p.as_os_str().as_encoded_bytes().len() > 107 {
                return Err(bad(3));
            }
            no_symlinks(p, true)?;
            runtime_ownership::candidate(p)?;
        }
        // Default: the external runtime owns the helper. Explicit opt-in lets
        // the persistent lifetime own one validated direct child; no fallback.
        // The managed owner separately admits the executable and socket.

        Ok(())
    }
}
/// This is deliberately compatible with Linux 4.4/MIPS; simulation retains the stricter host guard.
pub(crate) fn guard() -> Result<()> {
    if !cfg!(target_os = "linux") {
        return Err(bad(9));
    }
    if settings().is_some_and(|s| s.discard_audio) {
        crate::host_only(false)?;
    }
    Ok(())
}

#[cfg(any(test, feature = "qualification"))]
pub(crate) fn fixture_checks() -> Result<u32> {
    let mut nonce = [0u8; 8];
    openssl::rand::rand_bytes(&mut nonce).map_err(|_| bad(13))?;
    let root = PathBuf::from(format!(
        "/tmp/disc-service-config-{}-{}",
        std::process::id(),
        u64::from_be_bytes(nonce)
    ));
    fs::create_dir(&root).map_err(|_| bad(13))?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).map_err(|_| bad(13))?;
    let result = (|| {
        fs::create_dir(root.join("vault")).map_err(|_| bad(13))?;
        fs::create_dir(root.join("scratch")).map_err(|_| bad(13))?;
        for p in [root.join("vault"), root.join("scratch")] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o700)).map_err(|_| bad(13))?;
        }
        let mut value = Settings {
            state_dir: root.clone(),
            vault_dir: root.join("vault"),
            scratch_dir: root.join("scratch"),
            catalog_socket: root.join("catalog.sock"),
            audio_socket: root.join("audio.sock"),
            audio_helper: root.join("helper"),
            manage_audio_helper: false,
            discard_audio: false,
            persistent: true,
        };
        fs::write(&value.audio_helper, b"fixture-not-executed").map_err(|_| bad(13))?;
        fs::set_permissions(&value.audio_helper, fs::Permissions::from_mode(0o700))
            .map_err(|_| bad(13))?;
        let mut n = 0;
        let mut check = |v: bool| -> Result<()> {
            if !v {
                return Err(bad(13));
            }
            n += 1;
            Ok(())
        };
        check(value.validate().is_ok())?;
        // Credential alias is rejected on every host, including tmpfs /tmp.
        let mut alias = value.clone();
        alias.scratch_dir = alias.vault_dir.clone();
        check(alias.validate_storage().is_err())?;
        check(settings().is_none())?;
        check(value.persistent && !value.discard_audio)?;
        check(!owned_private_directory(
            true,
            unsafe { libc::geteuid() }.wrapping_add(1),
            0o700,
        ))?;
        check(!owned_private_directory(
            false,
            unsafe { libc::geteuid() },
            0o700,
        ))?;
        check(clean(Path::new("relative/path")).is_err())?;
        check(clean(Path::new("/tmp/../vault")).is_err())?;
        let original = value.scratch_dir.clone();
        value.scratch_dir = value.vault_dir.clone();
        check(value.validate().is_err())?;
        value.scratch_dir = original;
        let original = value.audio_socket.clone();
        value.audio_socket = root.parent().unwrap().join("outside.sock");
        check(value.validate().is_err())?;
        value.audio_socket = original;
        fs::set_permissions(&value.vault_dir, fs::Permissions::from_mode(0o755))
            .map_err(|_| bad(13))?;
        check(value.validate().is_err())?;
        fs::set_permissions(&value.vault_dir, fs::Permissions::from_mode(0o700))
            .map_err(|_| bad(13))?;
        std::os::unix::fs::symlink("helper", &value.audio_socket).map_err(|_| bad(13))?;
        check(value.validate().is_err())?;
        fs::remove_file(&value.audio_socket).map_err(|_| bad(13))?;
        let original = value.audio_helper.clone();
        value.audio_helper = value.catalog_socket.clone();
        check(value.validate().is_err())?;
        value.audio_helper = original;
        check(directory(&root)?.0 == fs::symlink_metadata(&root).map_err(|_| bad(13))?.dev())?;
        check(
            Settings::parse(
                ["--simulation-discard", "--simulation-discard"]
                    .into_iter()
                    .map(str::to_string),
            )
            .is_err(),
        )?;
        check(Settings::parse(["--unknown", "/tmp"].into_iter().map(str::to_string)).is_err())?;
        value.discard_audio = true;
        fs::remove_file(&value.audio_helper).map_err(|_| bad(13))?;
        check(value.validate().is_ok())?;
        Ok(n)
    })();
    // Only fixture-owned paths are removed; no configured service path is touched.
    let cleanup = fs::remove_dir_all(&root).map_err(|_| bad(13));
    cleanup?;
    result
}

pub(crate) fn prepare_scratch() -> Result<()> {
    let value = settings().ok_or_else(|| bad(3))?;
    value.validate()?;
    librespot_audio::scratch::prepare(&value.scratch_dir, &value.vault_dir,
        librespot_audio::scratch::RAM_LIMITS).map_err(|_| Failure::new("scratch", 9))
}

pub(crate) fn own_runtime() -> Result<std::fs::File> {
    let value = settings().ok_or_else(|| bad(3))?;
    let owner = runtime_ownership::acquire(value)?;
    let scratch = librespot_audio::scratch::ScratchSpace::open(
        &value.scratch_dir, &value.vault_dir, librespot_audio::scratch::RAM_LIMITS,
    ).map_err(|_| Failure::new("scratch", 9))?;
    scratch.cleanup_stale().map_err(|_| Failure::new("scratch", 9))?;
    Ok(owner)
}

// The supervisor holds the state-directory lock for its entire lifetime.
// Remember which private directory had an empty slot before starting a child.
pub(crate) struct StartupSocket((u64, u64));

impl StartupSocket {
    pub(crate) fn vacant(path: &Path) -> Result<Self> {
        let parent = directory(path.parent().ok_or_else(|| bad(3))?)?;
        if runtime_ownership::candidate(path)?.is_some() { return Err(bad(7)); }
        Ok(Self(parent))
    }

    pub(crate) fn recover(self, path: &Path) -> Result<()> {
        let dir = path.parent().ok_or_else(|| bad(3))?;
        runtime_ownership::remove_orphans(dir, self.0, &[path])
    }
}

mod runtime_ownership {
    use super::*;
    use std::{
        fs::{File, Metadata},
        io::Read,
        os::unix::{ffi::OsStrExt, fs::FileTypeExt},
    };

    fn same(a: &Metadata, b: &Metadata) -> bool {
        (a.dev(), a.ino(), a.mode(), a.nlink(), a.uid(), a.gid(), a.len(),
            a.mtime(), a.mtime_nsec(), a.ctime(), a.ctime_nsec())
            == (b.dev(), b.ino(), b.mode(), b.nlink(), b.uid(), b.gid(), b.len(),
                b.mtime(), b.mtime_nsec(), b.ctime(), b.ctime_nsec())
    }

    // With umask 077 a crash between bind and chmod leaves 0700.
    // Only orphan recovery admits this intermediate mode. A ready helper
    // must still have a 0600 socket.
    pub(super) fn candidate(path: &Path) -> Result<Option<Metadata>> {
        match fs::symlink_metadata(path) {
            Ok(m) if m.file_type().is_socket() && m.uid() == unsafe { libc::geteuid() }
                && matches!(m.mode() & 0o7777, 0o600 | 0o700) && m.nlink() == 1 => Ok(Some(m)),
            Ok(_) => Err(bad(7)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(bad(13)),
        }
    }

    // Kernel UNIX socket inode numbers are not filesystem inode numbers. Match
    // names, including the helper's /proc/self/fd/N/audio.sock bind spelling.
    // Same-basename ambiguity refuses recovery rather than deleting a live node.
    fn kernel_absent(table: &[u8], paths: &[&Path]) -> Result<()> {
        if table.len() > 1024 * 1024 || !table.ends_with(b"\n") { return Err(bad(13)); }
        let mut lines = table.split(|&b| b == b'\n');
        if lines.next().map(|l| l.split(|b| b.is_ascii_whitespace()).filter(|f| !f.is_empty()).collect::<Vec<_>>())
            != Some(vec![b"Num".as_slice(), b"RefCount", b"Protocol", b"Flags", b"Type", b"St", b"Inode", b"Path"])
        { return Err(bad(13)); }
        for line in lines {
            if line.is_empty() { continue; }
            let mut rest = line;
            for column in 0..7 {
                rest = rest.trim_ascii_start();
                let end = rest.iter().position(u8::is_ascii_whitespace).unwrap_or(rest.len());
                let field = &rest[..end];
                let number = if column == 0 { field.strip_suffix(b":").ok_or_else(|| bad(13))? } else { field };
                if number.is_empty() || number.len() > 20 || !number.iter().all(|b|
                    if column == 6 { b.is_ascii_digit() } else { b.is_ascii_hexdigit() })
                { return Err(bad(13)); }
                rest = &rest[end..];
            }
            let name = rest.trim_ascii_start();
            for path in paths {
                let full = path.as_os_str().as_bytes();
                let leaf = path.file_name().ok_or_else(|| bad(3))?.as_bytes();
                if name == full || name.rsplit(|&b| b == b'/').next() == Some(leaf) {
                    return Err(bad(7));
                }
            }
        }
        Ok(())
    }

    // /proc/net/unix keeps the original bind name after rename. Probe the
    // actual inode too. On Linux a datagram connect to a bound stream
    // socket fails with EPROTOTYPE even before listen, without queueing
    // a connection. Only ECONNREFUSED is evidence of an abandoned node.
    fn require_orphan(path: &Path) -> Result<()> {
        let probe = std::os::unix::net::UnixDatagram::unbound().map_err(|_| bad(13))?;
        probe.set_nonblocking(true).map_err(|_| bad(13))?;
        match probe.connect(path) {
            Err(e) if e.raw_os_error() == Some(libc::ECONNREFUSED) => Ok(()),
            _ => Err(bad(7)),
        }
    }

    fn remove_unchanged(path: &Path, before: &Metadata) -> Result<()> {
        let now = candidate(path)?.ok_or_else(|| bad(7))?;
        if !same(before, &now) { return Err(bad(7)); }
        fs::remove_file(path).map_err(|_| bad(13))
    }

    pub(super) fn acquire(settings: &Settings) -> Result<File> {
        settings.validate()?;
        let expected = directory(&settings.state_dir)?;
        let owner = OpenOptions::new().read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&settings.state_dir).map_err(|_| bad(13))?;
        let meta = owner.metadata().map_err(|_| bad(13))?;
        if !owned_private_directory(meta.is_dir(), meta.uid(), meta.mode())
            || (meta.dev(), meta.ino()) != expected
            || unsafe { libc::flock(owner.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
        { return Err(bad(7)); }
        remove_orphans(&settings.state_dir, expected, &[&settings.catalog_socket, &settings.audio_socket])?;
        Ok(owner)
    }

    pub(super) fn remove_orphans(dir: &Path, expected: (u64, u64), paths: &[&Path]) -> Result<()> {
        if directory(dir)? != expected { return Err(bad(7)); }
        let mut stale = Vec::new();
        for &path in paths {
            if let Some(meta) = candidate(path)? { stale.push((path, meta)); }
        }
        if !stale.is_empty() {
            let mut table = Vec::new();
            OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open("/proc/net/unix").map_err(|_| bad(13))?
                .take(1024 * 1024 + 1).read_to_end(&mut table).map_err(|_| bad(13))?;
            kernel_absent(&table, &stale.iter().map(|(path, _)| *path).collect::<Vec<_>>())?;
            // Check every candidate before changing any; retain the state-dir lock
            // through both actors' retirement. Vault's separate lock is untouched.
            if directory(dir)? != expected { return Err(bad(7)); }
            for (path, meta) in &stale {
                require_orphan(path)?;
                if !candidate(path)?.is_some_and(|now| same(meta, &now)) { return Err(bad(7)); }
            }
            for (path, meta) in stale { remove_unchanged(path, &meta)?; }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{os::fd::{FromRawFd, OwnedFd}, os::unix::{fs::DirBuilderExt, net::UnixListener},
            sync::atomic::{AtomicUsize, Ordering}};

        static NEXT: AtomicUsize = AtomicUsize::new(0);
        struct Fixture(Settings);
        impl Fixture {
            fn new() -> Self {
                let root = std::env::temp_dir().join(format!("disc-socket-owner-{}-{}",
                    std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
                fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
                for name in ["vault", "scratch"] { fs::DirBuilder::new().mode(0o700).create(root.join(name)).unwrap(); }
                Self(Settings { vault_dir: root.join("vault"), scratch_dir: root.join("scratch"),
                    catalog_socket: root.join("catalog.sock"), audio_socket: root.join("audio.sock"),
                    state_dir: root, ..Settings::default() })
            }
        }
        impl Drop for Fixture { fn drop(&mut self) { fs::remove_dir_all(&self.0.state_dir).unwrap(); } }
        fn listen(path: &Path) -> UnixListener {
            let listener = UnixListener::bind(path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
            listener
        }
        fn bound(path: &Path) -> OwnedFd {
            let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
            assert!(fd >= 0);
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
            address.sun_family = libc::AF_UNIX as libc::sa_family_t;
            let name = path.as_os_str().as_bytes();
            assert!(name.len() < address.sun_path.len());
            for (to, from) in address.sun_path.iter_mut().zip(name) { *to = *from as libc::c_char; }
            assert_eq!(unsafe { libc::bind(fd.as_raw_fd(), (&address as *const libc::sockaddr_un).cast(),
                std::mem::size_of_val(&address) as libc::socklen_t) }, 0);
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
            fd
        }

        #[test]
        fn scratch_may_live_outside_state_but_must_be_tmpfs() {
            let mut f = Fixture::new();
            // A credential alias fails regardless of the host TMPDIR filesystem.
            let mut alias = f.0.clone();
            alias.scratch_dir = alias.vault_dir.clone();
            assert!(alias.validate_storage().is_err());
            let ram = PathBuf::from(format!("/dev/shm/disc-config-{}-{}",
                std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            fs::DirBuilder::new().mode(0o700).create(&ram).unwrap();
            f.0.scratch_dir = ram.clone();
            assert!(f.0.validate().is_ok());
            assert!(f.0.validate_storage().is_ok());
            fs::set_permissions(&ram, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(f.0.validate().is_err());
            fs::remove_dir(&ram).unwrap();
        }

        #[test]
        fn interrupted_bind_recovers_only_private_orphans() {
            let f = Fixture::new();
            for path in [&f.0.catalog_socket, &f.0.audio_socket] {
                let listener = listen(path);
                fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
                assert!(acquire(&f.0).is_err());
                assert!(path.exists());
                drop(listener);
                let _owner = acquire(&f.0).unwrap_or_else(|_| panic!("private socket left between bind and chmod"));
                assert!(!path.exists());
            }
        }

        #[test]
        fn orphan_pair_and_restart_preserve_vault() {
            let f = Fixture::new();
            fs::write(f.0.vault_dir.join("sentinel"), b"unchanged").unwrap();
            drop(listen(&f.0.catalog_socket)); drop(listen(&f.0.audio_socket));
            let owner = acquire(&f.0).unwrap_or_else(|_| panic!("orphan ownership refused"));
            assert!(!f.0.catalog_socket.exists() && !f.0.audio_socket.exists());
            let catalog = listen(&f.0.catalog_socket); let audio = listen(&f.0.audio_socket);
            assert!(acquire(&f.0).is_err());
            drop(catalog); drop(audio); drop(owner);
            let _restarted = acquire(&f.0).unwrap_or_else(|_| panic!("restart ownership refused"));
            assert!(!f.0.catalog_socket.exists() && !f.0.audio_socket.exists());
            assert_eq!(fs::read(f.0.vault_dir.join("sentinel")).unwrap(), b"unchanged");
        }

        #[test]
        fn live_and_bound_without_listen_are_not_unlinked() {
            for listening in [false, true] {
                let f = Fixture::new();
                let fd = bound(&f.0.catalog_socket);
                if listening { assert_eq!(unsafe { libc::listen(fd.as_raw_fd(), 1) }, 0); }
                let before = fs::symlink_metadata(&f.0.catalog_socket).unwrap();
                assert!(acquire(&f.0).is_err());
                assert!(same(&before, &fs::symlink_metadata(&f.0.catalog_socket).unwrap()));
            }
        }

        #[test]
        fn interrupted_bind_preserves_renamed_bound_sockets() {
            for listening in [false, true] {
                let f = Fixture::new();
                drop(listen(&f.0.catalog_socket));
                let original = f.0.state_dir.join("other.sock");
                let fd = bound(&original);
                if listening { assert_eq!(unsafe { libc::listen(fd.as_raw_fd(), 1) }, 0); }
                fs::rename(original, &f.0.audio_socket).unwrap();
                assert!(acquire(&f.0).is_err());
                assert!(f.0.catalog_socket.exists() && f.0.audio_socket.exists());
                drop(fd);
                assert!(acquire(&f.0).is_ok());
            }
        }

        #[test]
        fn fd_relative_helper_listener_is_not_unlinked() {
            let f = Fixture::new();
            drop(listen(&f.0.catalog_socket));
            let directory = File::open(&f.0.state_dir).unwrap();
            let alias = PathBuf::from(format!("/proc/self/fd/{}/audio.sock", directory.as_raw_fd()));
            let _helper = listen(&alias);
            let before = fs::symlink_metadata(&f.0.audio_socket).unwrap();
            assert!(acquire(&f.0).is_err());
            assert!(f.0.catalog_socket.exists()); // Refusal precedes either removal.
            assert!(same(&before, &fs::symlink_metadata(&f.0.audio_socket).unwrap()));
        }

        #[test]
        fn invalid_nodes_and_changed_identity_are_not_unlinked() {
            use std::os::unix::fs::symlink;
            let f = Fixture::new(); let path = &f.0.catalog_socket;
            fs::write(path, b"not a socket").unwrap(); assert!(acquire(&f.0).is_err());
            assert_eq!(fs::read(path).unwrap(), b"not a socket"); fs::remove_file(path).unwrap();
            symlink(&f.0.vault_dir, path).unwrap(); assert!(acquire(&f.0).is_err());
            assert!(path.is_symlink()); fs::remove_file(path).unwrap();
            drop(listen(path));
            fs::set_permissions(path, fs::Permissions::from_mode(0o660)).unwrap();
            assert!(acquire(&f.0).is_err()); assert!(path.exists());
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
            fs::hard_link(path, f.0.state_dir.join("alias.sock")).unwrap();
            assert!(acquire(&f.0).is_err()); assert!(path.exists());
            fs::remove_file(f.0.state_dir.join("alias.sock")).unwrap();
            let before = candidate(path).unwrap_or_else(|_| panic!("socket candidate refused")).unwrap();
            fs::rename(path, f.0.state_dir.join("old.sock")).unwrap(); drop(listen(path));
            assert!(remove_unchanged(path, &before).is_err()); assert!(path.exists());
        }

        #[test]
        fn concurrent_start_has_one_owner_and_no_same_directory_deadlock() {
            let f = Fixture::new();
            let start = std::sync::Arc::new(std::sync::Barrier::new(3));
            let hold = std::sync::Arc::new(std::sync::Barrier::new(3));
            let (send, receive) = std::sync::mpsc::channel();
            let mut threads = Vec::new();
            for _ in 0..2 {
                let (settings, start, hold, send) = (f.0.clone(), start.clone(), hold.clone(), send.clone());
                threads.push(std::thread::spawn(move || {
                    start.wait(); let owner = acquire(&settings);
                    let listener = owner.as_ref().ok().map(|_| listen(&settings.catalog_socket));
                    send.send(owner.is_ok()).unwrap(); hold.wait(); drop(listener); drop(owner);
                }));
            }
            start.wait();
            let results = [receive.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
                receive.recv_timeout(std::time::Duration::from_secs(2)).unwrap()];
            assert_eq!(results.into_iter().filter(|ok| *ok).count(), 1);
            hold.wait(); for thread in threads { thread.join().unwrap(); }
            assert!(acquire(&f.0).is_ok());
        }

        #[test]
        fn kernel_table_refuses_ambiguous_or_malformed_evidence() {
            let header = b"Num       RefCount Protocol Flags    Type St Inode Path\n";
            let path = Path::new("/usr/data/disc-spotify/audio.sock");
            assert!(kernel_absent(header, &[path]).is_ok());
            for name in ["/proc/self/fd/4/audio.sock", "/other/audio.sock", "/usr/data/disc-spotify/audio.sock"] {
                let row = format!("00000000: 00000002 00000000 00010000 0001 01 24532 {name}\n");
                assert!(kernel_absent(&[header.as_slice(), row.as_bytes()].concat(), &[path]).is_err());
            }
            for bad in [b"".as_slice(), b"bad header\n", b"Num RefCount Protocol Flags Type St Inode Path\ninvalid\n",
                b"Num RefCount Protocol Flags Type St Inode Path\n000: 2 0 0 1 1 1"] {
                assert!(kernel_absent(bad, &[path]).is_err());
            }
        }
    }
}

#[cfg(test)]
mod ram_directory_tests {
    use super::*;
    #[test]
    fn missing_ram_hierarchy_is_created_idempotently_and_rejects_redirects() {
        let root = PathBuf::from(format!("/dev/shm/disc-ram-dir-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(create_ram_children(&root).is_ok());
        assert!(create_ram_children(&root).is_ok());
        assert_eq!(fs::metadata(root.join("disc-spotify/scratch")).unwrap().mode() & 0o777, 0o700);
        fs::remove_dir(root.join("disc-spotify/scratch")).unwrap();
        std::os::unix::fs::symlink("..", root.join("disc-spotify/scratch")).unwrap();
        assert!(create_ram_children(&root).is_err());
        fs::remove_file(root.join("disc-spotify/scratch")).unwrap();
        fs::set_permissions(root.join("disc-spotify"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(create_ram_children(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
