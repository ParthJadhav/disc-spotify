//! Automatic local-key credential envelope. Whole-volume copies include its decryption key.
use librespot_core::authentication::Credentials;
use librespot_protocol::authentication::AuthenticationType;
use openssl::{
    base64,
    rand::rand_bytes,
    symm::{Cipher, Crypter, Mode},
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
};
use zeroize::{Zeroize, Zeroizing};

use crate::protocol::CLIENT_ID as CLIENT;
const MAGIC: &[u8; 8] = b"DISCVLT\x01";
const HEADER: usize = 24;
const MAX_CIPHER: usize = 24576;
const MAX_FILE: usize = HEADER + MAX_CIPHER + 16;
const KEY: &str = "key.bin";
const DATA: &str = "credentials.vault";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VaultError {
    Directory,
    Permissions,
    Busy,
    MissingKey,
    File,
    Limit,
    Format,
    Crypto,
    Identity,
    Write,
    Sync,
    Publish,
}
type Result<T> = std::result::Result<T, VaultError>;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Commit {
    Durable,
    Unconfirmed,
}

#[derive(Serialize)]
pub struct Payload {
    pub client_id: String,
    pub device_id: String,
    pub native_username: String,
    #[serde(with = "credential_json")]
    pub credentials: Credentials,
}
struct ProtectedCredentials(Credentials);
impl Drop for ProtectedCredentials {
    fn drop(&mut self) {
        self.0.auth_data.zeroize();
        if let Some(name) = &mut self.0.username {
            name.zeroize();
        }
    }
}
impl<'de> Deserialize<'de> for ProtectedCredentials {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        credential_json::deserialize(deserializer).map(Self)
    }
}
impl<'de> Deserialize<'de> for Payload {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            client_id: String,
            device_id: String,
            native_username: Zeroizing<String>,
            credentials: ProtectedCredentials,
        }
        let mut input = Input::deserialize(deserializer)?;
        Ok(Self {
            client_id: input.client_id,
            device_id: input.device_id,
            native_username: input.native_username.to_string(),
            credentials: std::mem::take(&mut input.credentials.0),
        })
    }
}
impl Drop for Payload {
    fn drop(&mut self) {
        self.native_username.zeroize();
        self.credentials.auth_data.zeroize();
        if let Some(name) = &mut self.credentials.username {
            name.zeroize();
        }
    }
}
mod credential_json {
    use super::*;
    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Encoded {
        username: Zeroizing<String>,
        auth_type: i32,
        auth_data: Zeroizing<String>,
    }
    pub fn serialize<S: serde::Serializer>(
        credentials: &Credentials,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        Encoded {
            username: Zeroizing::new(credentials.username.clone().unwrap_or_default()),
            auth_type: credentials.auth_type as i32,
            auth_data: Zeroizing::new(base64::encode_block(&credentials.auth_data)),
        }
        .serialize(serializer)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Credentials, D::Error> {
        let encoded = Encoded::deserialize(deserializer)?;
        if encoded.auth_type != 1 || encoded.auth_data.len() > 21848 {
            return Err(serde::de::Error::custom("vault_credentials"));
        }
        let decoded = Zeroizing::new(
            base64::decode_block(&encoded.auth_data)
                .map_err(|_| serde::de::Error::custom("vault_credentials"))?,
        );
        let canonical = Zeroizing::new(base64::encode_block(&decoded));
        if *canonical != *encoded.auth_data || decoded.is_empty() || decoded.len() > 16384 {
            return Err(serde::de::Error::custom("vault_credentials"));
        }
        Ok(Credentials {
            username: Some(encoded.username.to_string()),
            auth_type: AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
            auth_data: decoded.to_vec(),
        })
    }
}

fn username(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 256
        && value != "UNKNOWN"
        && !value.chars().any(char::is_control)
}
fn device(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
        && value.as_bytes()[14] == b'4'
        && matches!(value.as_bytes()[19], b'8' | b'9' | b'a' | b'b')
}
impl Payload {
    pub fn valid(&self) -> bool {
        self.client_id == CLIENT
            && device(&self.device_id)
            && username(&self.native_username)
            && self.credentials.username.as_deref() == Some(self.native_username.as_str())
            && self.credentials.auth_type
                == AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS
            && (1..=16384).contains(&self.credentials.auth_data.len())
    }
}

fn encrypt(key: &[u8; 32], plain: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if plain.is_empty() || plain.len() > MAX_CIPHER {
        return Err(VaultError::Limit);
    }
    let mut header = [0u8; HEADER];
    header[..8].copy_from_slice(MAGIC);
    rand_bytes(&mut header[8..20]).map_err(|_| VaultError::Crypto)?;
    header[20..24].copy_from_slice(&(plain.len() as u32).to_be_bytes());
    let cipher = Cipher::aes_256_gcm();
    let mut crypter = Crypter::new(cipher, Mode::Encrypt, key, Some(&header[8..20]))
        .map_err(|_| VaultError::Crypto)?;
    crypter.pad(false);
    crypter
        .aad_update(&header)
        .map_err(|_| VaultError::Crypto)?;
    let mut ciphertext = Zeroizing::new(vec![0u8; plain.len() + cipher.block_size()]);
    let count = crypter
        .update(plain, &mut ciphertext)
        .map_err(|_| VaultError::Crypto)?;
    let final_count = crypter
        .finalize(&mut ciphertext[count..])
        .map_err(|_| VaultError::Crypto)?;
    ciphertext.truncate(count + final_count);
    if ciphertext.len() != plain.len() {
        return Err(VaultError::Crypto);
    }
    let mut tag = [0u8; 16];
    crypter.get_tag(&mut tag).map_err(|_| VaultError::Crypto)?;
    let mut envelope = Zeroizing::new(Vec::with_capacity(HEADER + ciphertext.len() + 16));
    envelope.extend(header);
    envelope.extend_from_slice(&ciphertext);
    envelope.extend(tag);
    Ok(envelope)
}

fn decrypt(key: &[u8; 32], envelope: &[u8]) -> Result<Payload> {
    // All fixed-width reads and allocation sizes are validated before touching the cipher.
    if envelope.len() < HEADER + 17 || envelope.len() > MAX_FILE || &envelope[..8] != MAGIC {
        return Err(VaultError::Format);
    }
    let length = u32::from_be_bytes(
        envelope[20..24]
            .try_into()
            .map_err(|_| VaultError::Format)?,
    ) as usize;
    if length == 0 || length > MAX_CIPHER || envelope.len() != HEADER + length + 16 {
        return Err(VaultError::Format);
    }
    let cipher = Cipher::aes_256_gcm();
    let mut crypter = Crypter::new(cipher, Mode::Decrypt, key, Some(&envelope[8..20]))
        .map_err(|_| VaultError::Crypto)?;
    crypter.pad(false);
    crypter
        .aad_update(&envelope[..HEADER])
        .map_err(|_| VaultError::Crypto)?;
    crypter
        .set_tag(&envelope[HEADER + length..])
        .map_err(|_| VaultError::Crypto)?;
    let mut plain = Zeroizing::new(vec![0u8; length + cipher.block_size()]);
    let count = crypter
        .update(&envelope[HEADER..HEADER + length], &mut plain)
        .map_err(|_| VaultError::Crypto)?;
    let final_count = crypter
        .finalize(&mut plain[count..])
        .map_err(|_| VaultError::Crypto)?;
    plain.truncate(count + final_count);
    let payload: Payload = serde_json::from_slice(&plain).map_err(|_| VaultError::Format)?;
    if !payload.valid() {
        return Err(VaultError::Identity);
    }
    Ok(payload)
}

pub struct Vault {
    dir: File,
    key: Zeroizing<[u8; 32]>,
}
impl Vault {
    /// Initial setup may create a key only in an empty vault. Ciphertext without a key is an error.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_inner(path, true)
    }
    /// The resume probe never creates a directory or key.
    #[cfg(any(test, feature = "qualification"))]
    pub fn open_existing(path: &Path) -> Result<Self> {
        Self::open_inner(path, false)
    }
    fn open_inner(path: &Path, create: bool) -> Result<Self> {
        if create {
            match fs::DirBuilder::new().mode(0o700).create(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(VaultError::Directory),
            }
        }
        let dir=Self::lock_directory(path)?;
        let mut vault = Self {
            dir,
            key: Zeroizing::new([0; 32]),
        };
        Self::clean_temporary(&vault.dir)?;
        match vault.read(KEY, 32)? {
            Some(bytes) if bytes.len() == 32 => vault.key.copy_from_slice(&bytes),
            Some(_) => return Err(VaultError::Format),
            None => {
                if vault.exists(DATA)? || !create {
                    return Err(VaultError::MissingKey);
                }
                if !vault.empty_directory()? {
                    return Err(VaultError::Format);
                }
                rand_bytes(vault.key.as_mut()).map_err(|_| VaultError::Crypto)?;
                let outcome = vault.publish(KEY, vault.key.as_ref(), false, || {
                    vault.dir.sync_all().is_ok()
                })?;
                if outcome != Commit::Durable {
                    return Err(VaultError::Sync);
                }
            }
        }
        // Never defer rejection of an existing nonregular/foreign credential entry.
        if vault.exists(DATA)? {
            let _ = vault.read(DATA, MAX_FILE)?;
        }
        Ok(vault)
    }
    fn lock_directory(path:&Path)->Result<File> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map_err(|_| VaultError::Directory)?;
        let meta = dir.metadata().map_err(|_| VaultError::Directory)?;
        if !meta.is_dir()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o7777 != 0o700
        {
            return Err(VaultError::Permissions);
        }
        if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(VaultError::Busy);
        }
        Ok(dir)
    }
    /// Explicit recovery erase: never decode or validate corrupt leaf contents.
    pub fn erase(path:&Path)->Result<()> {
        Self {dir:Self::lock_directory(path)?,key:Zeroizing::new([0;32])}.remove()
    }
    // The vault flock is held. Only our exact random temporary names and private
    // regular files may be retired; never follow links or recurse.
    fn clean_temporary(dir:&File)->Result<()> {
        let path=format!("/proc/self/fd/{}",dir.as_raw_fd());
        let mut removed=false;
        for entry in fs::read_dir(path).map_err(|_|VaultError::Directory)? {
            let entry=entry.map_err(|_|VaultError::Directory)?;
            let name=entry.file_name();let Some(name)=name.to_str() else {continue;};
            let Some(suffix)=name.strip_prefix(".vault-") else {continue;};
            if suffix.len()!=32 || !suffix.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)) {continue;}
            let info=fs::symlink_metadata(entry.path()).map_err(|_|VaultError::File)?;
            if !info.is_file() || info.uid()!=unsafe{libc::geteuid()} || info.mode()&0o7777!=0o600 {return Err(VaultError::Permissions);}
            let name=CString::new(name).map_err(|_|VaultError::File)?;
            if unsafe{libc::unlinkat(dir.as_raw_fd(),name.as_ptr(),0)}!=0 {return Err(VaultError::File);}
            removed=true;
        }
        if removed {dir.sync_all().map_err(|_|VaultError::Sync)?;}
        Ok(())
    }
    fn child(&self, name: &str, flags: i32) -> Result<File> {
        let name = CString::new(name).map_err(|_| VaultError::File)?;
        let fd = unsafe {
            libc::openat(
                self.dir.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(VaultError::File);
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    fn empty_directory(&self) -> Result<bool> {
        // Enumerate the pinned descriptor, never a caller-controlled pathname after opening.
        let duplicate = unsafe { libc::fcntl(self.dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if duplicate < 0 {
            return Err(VaultError::Directory);
        }
        let directory = unsafe { libc::fdopendir(duplicate) };
        if directory.is_null() {
            unsafe { libc::close(duplicate) };
            return Err(VaultError::Directory);
        }
        let result = (|| {
            loop {
                unsafe { *libc::__errno_location() = 0 };
                let entry = unsafe { libc::readdir(directory) };
                if entry.is_null() {
                    return if unsafe { *libc::__errno_location() } == 0 {
                        Ok(true)
                    } else {
                        Err(VaultError::Directory)
                    };
                }
                let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
                if name != b"." && name != b".." {
                    return Ok(false);
                }
            }
        })();
        let closed = unsafe { libc::closedir(directory) };
        if closed != 0 {
            return Err(VaultError::Directory);
        }
        result
    }
    fn exists(&self, name: &str) -> Result<bool> {
        let name = CString::new(name).map_err(|_| VaultError::File)?;
        let mut meta: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::fstatat(
                self.dir.as_raw_fd(),
                name.as_ptr(),
                &mut meta,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } == 0
        {
            return Ok(true);
        }
        if std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound {
            Ok(false)
        } else {
            Err(VaultError::File)
        }
    }
    fn read(&self, name: &str, limit: usize) -> Result<Option<Zeroizing<Vec<u8>>>> {
        if !self.exists(name)? {
            return Ok(None);
        }
        let file = self.child(name, libc::O_RDONLY | libc::O_NONBLOCK)?;
        let meta = file.metadata().map_err(|_| VaultError::File)?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o7777 != 0o600
        {
            return Err(VaultError::Permissions);
        }
        if meta.len() > limit as u64 {
            return Err(VaultError::Limit);
        }
        let mut bytes = Zeroizing::new(Vec::new());
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| VaultError::File)?;
        if bytes.len() > limit {
            return Err(VaultError::Limit);
        }
        Ok(Some(bytes))
    }
    fn publish(
        &self,
        name: &str,
        bytes: &[u8],
        replace: bool,
        sync: impl FnOnce() -> bool,
    ) -> Result<Commit> {
        let mut random = [0u8; 16];
        rand_bytes(&mut random).map_err(|_| VaultError::Crypto)?;
        let temporary = format!(
            ".vault-{}",
            random
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let mut created = false;
        let result = (|| {
            let mut file = self.child(&temporary, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
            created = true;
            file.write_all(bytes).map_err(|_| VaultError::Write)?;
            file.sync_all().map_err(|_| VaultError::Sync)?;
            let from = CString::new(temporary.as_str()).map_err(|_| VaultError::Publish)?;
            let to = CString::new(name).map_err(|_| VaultError::Publish)?;
            let status = unsafe {
                if replace {
                    libc::renameat(
                        self.dir.as_raw_fd(),
                        from.as_ptr(),
                        self.dir.as_raw_fd(),
                        to.as_ptr(),
                    )
                } else {
                    libc::linkat(
                        self.dir.as_raw_fd(),
                        from.as_ptr(),
                        self.dir.as_raw_fd(),
                        to.as_ptr(),
                        0,
                    )
                }
            };
            if status != 0 {
                return Err(VaultError::Publish);
            }
            if !replace && unsafe { libc::unlinkat(self.dir.as_raw_fd(), from.as_ptr(), 0) } != 0 {
                return Ok(Commit::Unconfirmed);
            }
            created = false;
            Ok(if sync() {
                Commit::Durable
            } else {
                Commit::Unconfirmed
            })
        })();
        if created {
            let name = CString::new(temporary).map_err(|_| VaultError::File)?;
            unsafe { libc::unlinkat(self.dir.as_raw_fd(), name.as_ptr(), 0) };
        }
        result
    }
    pub fn load(
        &self,
        client: &str,
        device: Option<&str>,
        native_username: Option<&str>,
    ) -> Result<Option<Payload>> {
        self.verify_key()?;
        let Some(bytes) = self.read(DATA, MAX_FILE)? else {
            return Ok(None);
        };
        let payload = decrypt(&self.key, &bytes)?;
        if payload.client_id != client
            || device.is_some_and(|expected| payload.device_id != expected)
            || native_username.is_some_and(|expected| payload.native_username != expected)
        {
            return Err(VaultError::Identity);
        }
        Ok(Some(payload))
    }
    fn verify_key(&self) -> Result<()> {
        let bytes = self.read(KEY, 32)?.ok_or(VaultError::MissingKey)?;
        if bytes.len() != 32 || !openssl::memcmp::eq(&bytes, self.key.as_ref()) {
            return Err(VaultError::Crypto);
        }
        Ok(())
    }
    pub fn save(&self, payload: &Payload) -> Result<Commit> {
        self.save_inner(payload, || self.dir.sync_all().is_ok())
    }
    fn save_inner(&self, payload: &Payload, sync: impl FnOnce() -> bool) -> Result<Commit> {
        if !payload.valid() {
            return Err(VaultError::Identity);
        }
        let previous=self.load(&payload.client_id,Some(&payload.device_id),Some(&payload.native_username))?;
        if previous.as_ref().is_some_and(|old|same(old,payload)) {
            return Ok(if sync() {Commit::Durable}else{Commit::Unconfirmed});
        }
        let plain = Zeroizing::new(serde_json::to_vec(payload).map_err(|_| VaultError::Format)?);
        let ciphertext = encrypt(&self.key, &plain)?;
        self.publish(DATA, &ciphertext, true, sync)
    }
    pub fn remove(self) -> Result<()> {
        let mut synced = false;
        let path=format!("/proc/self/fd/{}",self.dir.as_raw_fd());
        for entry in fs::read_dir(path).map_err(|_|VaultError::Directory)? {
            let entry=entry.map_err(|_|VaultError::Directory)?;
            let name=entry.file_name();let Some(name)=name.to_str() else {continue;};
            let temporary=name.strip_prefix(".vault-").is_some_and(|s|s.len()==32 && s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)));
            if name!=DATA && name!=KEY && !temporary {continue;}
            let name=CString::new(name).map_err(|_|VaultError::File)?;
            // unlinkat removes the pinned directory entry, including a symlink,
            // without opening its target or modifying any external hard link.
            if unsafe {libc::unlinkat(self.dir.as_raw_fd(),name.as_ptr(),0)}!=0 {return Err(VaultError::File);}
            self.dir.sync_all().map_err(|_|VaultError::Sync)?;
            synced = true;
        }
        // A previous erase may have unlinked the final entry but failed to
        // persist that change. An empty retry still needs a successful sync.
        if !synced {
            self.dir.sync_all().map_err(|_| VaultError::Sync)?;
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "qualification"))]
fn synthetic() -> Payload {
    Payload {
        client_id: CLIENT.into(),
        device_id: "01234567-89ab-4cde-8fab-0123456789ab".into(),
        native_username: "SYNTHETIC-VAULT-USER".into(),
        credentials: Credentials {
            username: Some("SYNTHETIC-VAULT-USER".into()),
            auth_type: AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
            auth_data: b"SYNTHETIC-VAULT-CREDENTIALS".to_vec(),
        },
    }
}
fn same(a: &Payload, b: &Payload) -> bool {
    a.client_id == b.client_id
        && a.device_id == b.device_id
        && a.native_username == b.native_username
        && a.credentials == b.credentials
}

#[cfg(any(test, feature = "qualification"))]
pub fn fixture(mode: &str) -> Result<u32> {
    let path = Path::new("/vault");
    let expected = synthetic();
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<()> {
        if !passed {
            return Err(VaultError::Format);
        }
        checks += 1;
        Ok(())
    };
    match mode {
        "save" => {
            let vault = Vault::open(path)?;
            check(expected.valid())?;
            check(vault.save(&expected)? == Commit::Durable)?;
            check(
                vault
                    .load(
                        CLIENT,
                        Some(&expected.device_id),
                        Some(&expected.native_username),
                    )?
                    .is_some_and(|p| same(&p, &expected)),
            )?;
            let bytes = vault.read(DATA, MAX_FILE)?.ok_or(VaultError::File)?;
            check(
                !bytes
                    .windows(expected.credentials.auth_data.len())
                    .any(|v| v == expected.credentials.auth_data)
                    && !bytes
                        .windows(expected.native_username.len())
                        .any(|v| v == expected.native_username.as_bytes()),
            )?;
        }
        "load" => {
            let vault = Vault::open_existing(path)?;
            check(
                vault
                    .load(
                        CLIENT,
                        Some(&expected.device_id),
                        Some(&expected.native_username),
                    )?
                    .is_some_and(|p| same(&p, &expected)),
            )?;
            check(
                vault
                    .load("00000000000000000000000000000000", None, None)
                    .is_err(),
            )?;
            check(
                vault
                    .load(CLIENT, Some("00000000-0000-4000-8000-000000000000"), None)
                    .is_err(),
            )?;
            check(vault.load(CLIENT, None, Some("wrong-user")).is_err())?;
        }
        "erase" => {
            let vault = Vault::open_existing(path)?;
            vault.remove()?;
            check([KEY, DATA].iter().all(|name| {
                fs::symlink_metadata(path.join(name))
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            }))?;
        }
        "faults" => return fixture_faults(path),
        _ => return Err(VaultError::Format),
    }
    Ok(checks)
}

#[cfg(any(test, feature = "qualification"))]
fn fixture_faults(path: &Path) -> Result<u32> {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<()> {
        if !passed {
            return Err(VaultError::Format);
        }
        checks += 1;
        Ok(())
    };
    let payload = synthetic();
    let key = Zeroizing::new([0x44u8; 32]);
    let plain = Zeroizing::new(serde_json::to_vec(&payload).map_err(|_| VaultError::Format)?);
    let encrypted = encrypt(&key, &plain)?;
    check(same(&decrypt(&key, &encrypted)?, &payload))?;
    let second = encrypt(&key, &plain)?;
    check(encrypted[8..20] != second[8..20])?;
    check(decrypt(&[0x55; 32], &encrypted).is_err())?;
    for index in [0, 7, 8, 19, 20, 23, 24, encrypted.len() - 1] {
        let mut altered = encrypted.clone();
        altered[index] ^= 1;
        check(decrypt(&key, &altered).is_err())?;
    }
    for length in [0, 7, 8, 19, 23, 24, encrypted.len() - 1] {
        check(decrypt(&key, &encrypted[..length]).is_err())?;
    }
    let mut altered = encrypted.clone();
    altered.push(0);
    check(decrypt(&key, &altered).is_err())?;
    altered[20..24].copy_from_slice(&((MAX_CIPHER + 1) as u32).to_be_bytes());
    check(decrypt(&key, &altered).is_err())?;
    let mut invalid = synthetic();
    invalid.credentials.auth_data.clear();
    check(!invalid.valid())?;
    invalid = synthetic();
    invalid.credentials.auth_data = vec![1; 16385];
    check(!invalid.valid())?;
    invalid = synthetic();
    invalid.client_id = "00000000000000000000000000000000".into();
    check(!invalid.valid())?;
    invalid = synthetic();
    invalid.credentials.auth_type = AuthenticationType::AUTHENTICATION_SPOTIFY_TOKEN;
    check(!invalid.valid())?;
    invalid = synthetic();
    invalid.credentials.username = Some("wrong-user".into());
    check(!invalid.valid())?;
    invalid = synthetic();
    invalid.device_id = "00000000-0000-0000-0000-000000000000".into();
    check(!invalid.valid())?;
    let mut maximal = synthetic();
    maximal.credentials.auth_data = vec![0x66; 16384];
    let maximal_plain =
        Zeroizing::new(serde_json::to_vec(&maximal).map_err(|_| VaultError::Format)?);
    check(
        maximal.valid()
            && maximal_plain.len() <= MAX_CIPHER
            && same(&decrypt(&key, &encrypt(&key, &maximal_plain)?)?, &maximal),
    )?;
    let text = std::str::from_utf8(&plain).map_err(|_| VaultError::Format)?;
    for corrupt in [
        text.replace(
            "\"client_id\":",
            "\"refresh_token\":\"SYNTHETIC-OAUTH\",\"client_id\":",
        ),
        text.replace(
            "\"auth_type\":1",
            "\"auth_type\":1,\"access_token\":\"SYNTHETIC-OAUTH\"",
        ),
        text.replace("\"auth_type\":1", "\"auth_type\":2"),
        text.replace(
            "\"native_username\":",
            "\"native_username\":\"duplicate\",\"native_username\":",
        ),
    ] {
        let corrupt = Zeroizing::new(corrupt);
        check(decrypt(&key, &encrypt(&key, corrupt.as_bytes())?).is_err())?;
    }
    // Filesystem probes use only a newly created, owned synthetic child; retained root data is untouched.
    let _parent = Vault::open(path)?;
    let mut random = [0u8; 16];
    rand_bytes(&mut random).map_err(|_| VaultError::Crypto)?;
    let child = path.join(format!(
        ".fixture-{}",
        random
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>()
    ));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&child)
        .map_err(|_| VaultError::Directory)?;
    let result: Result<()> = (|| {
        let vault = Vault::open(&child)?;
        check(matches!(Vault::open(&child), Err(VaultError::Busy)))?;
        check(vault.save_inner(&payload, || false)? == Commit::Unconfirmed)?;
        check(
            vault
                .load(CLIENT, None, None)?
                .is_some_and(|p| same(&p, &payload)),
        )?;
        let before = vault.read(KEY, 32)?.ok_or(VaultError::File)?;
        let cipher = vault.read(DATA, MAX_FILE)?.ok_or(VaultError::File)?;
        drop(vault);
        fs::remove_file(child.join(KEY)).map_err(|_| VaultError::File)?;
        check(matches!(Vault::open(&child), Err(VaultError::MissingKey)))?;
        check(
            !child.join(KEY).exists()
                && fs::read(child.join(DATA)).map_err(|_| VaultError::File)? == *cipher,
        )?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(child.join(KEY))
            .map_err(|_| VaultError::File)?;
        file.write_all(&before).map_err(|_| VaultError::Write)?;
        drop(file);
        fs::set_permissions(child.join(KEY), fs::Permissions::from_mode(0o644))
            .map_err(|_| VaultError::Permissions)?;
        check(matches!(
            Vault::open_existing(&child),
            Err(VaultError::Permissions)
        ))?;
        fs::set_permissions(child.join(KEY), fs::Permissions::from_mode(0o600))
            .map_err(|_| VaultError::Permissions)?;
        fs::set_permissions(child.join(DATA), fs::Permissions::from_mode(0o644))
            .map_err(|_| VaultError::Permissions)?;
        check(matches!(
            Vault::open_existing(&child),
            Err(VaultError::Permissions)
        ))?;
        fs::set_permissions(child.join(DATA), fs::Permissions::from_mode(0o600))
            .map_err(|_| VaultError::Permissions)?;
        fs::hard_link(child.join(KEY), child.join("extra-link")).map_err(|_| VaultError::File)?;
        check(matches!(
            Vault::open_existing(&child),
            Err(VaultError::Permissions)
        ))?;
        fs::remove_file(child.join("extra-link")).map_err(|_| VaultError::File)?;
        fs::set_permissions(&child, fs::Permissions::from_mode(0o755))
            .map_err(|_| VaultError::Permissions)?;
        check(matches!(
            Vault::open_existing(&child),
            Err(VaultError::Permissions)
        ))?;
        fs::set_permissions(&child, fs::Permissions::from_mode(0o700))
            .map_err(|_| VaultError::Permissions)?;
        // A corrupted existing envelope must never be silently replaced by save().
        let mut corrupted = cipher.clone();
        corrupted[HEADER] ^= 1;
        fs::write(child.join(DATA), &corrupted).map_err(|_| VaultError::Write)?;
        let vault = Vault::open_existing(&child)?;
        check(vault.load(CLIENT, None, None).is_err() && vault.save(&payload).is_err())?;
        check(
            vault
                .read(DATA, MAX_FILE)?
                .is_some_and(|bytes| *bytes == *corrupted),
        )?;
        drop(vault);
        fs::remove_file(child.join(KEY)).map_err(|_| VaultError::File)?;
        symlink(DATA, child.join(KEY)).map_err(|_| VaultError::File)?;
        check(Vault::open(&child).is_err())?;
        fs::remove_file(child.join(KEY)).map_err(|_| VaultError::File)?;
        fs::remove_file(child.join(DATA)).map_err(|_| VaultError::File)?;
        symlink(KEY, child.join(DATA)).map_err(|_| VaultError::File)?;
        check(matches!(Vault::open(&child), Err(VaultError::MissingKey)))?;
        check(!child.join(KEY).exists())?;
        fs::remove_file(child.join(DATA)).map_err(|_| VaultError::File)?;
        fs::write(child.join(".vault-orphan"), b"synthetic").map_err(|_| VaultError::Write)?;
        check(matches!(Vault::open(&child), Err(VaultError::Format)))?;
        check(
            !child.join(KEY).exists()
                && fs::read(child.join(".vault-orphan")).map_err(|_| VaultError::File)?
                    == b"synthetic",
        )?;
        Ok(())
    })();
    fs::remove_dir_all(&child).map_err(|_| VaultError::Directory)?;
    result?;
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt,symlink};
    #[test]
    fn erase_retry_must_sync_even_after_the_last_entry_disappears() {
        let path = std::env::temp_dir().join(format!("disc-sync-retry-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let vault = Vault::open(&path).ok().unwrap();
        assert!(vault.save(&synthetic()).is_ok());
        drop(vault);

        // O_PATH permits unlinkat but cannot be synced. Simulate a persistent
        // directory sync failure without touching anything outside this fixture.
        let fail_sync = || {
            let dir = OpenOptions::new().read(true)
                .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(&path).unwrap();
            Vault { dir, key: Zeroizing::new([0; 32]) }.remove()
        };
        assert!(matches!(fail_sync(), Err(VaultError::Sync)));
        if fs::read_dir(&path).unwrap().next().is_some() {
            assert!(matches!(fail_sync(), Err(VaultError::Sync)));
        }
        assert!(fs::read_dir(&path).unwrap().next().is_none());
        assert!(matches!(fail_sync(), Err(VaultError::Sync)), "empty retry reported success");

        assert!(Vault::erase(&path).is_ok());
        let reopened = Vault::open(&path).ok().unwrap();
        assert!(matches!(reopened.load(CLIENT, None, None), Ok(None)));
        assert!(reopened.remove().is_ok());
        fs::remove_dir(path).unwrap();
    }

    #[test]
    fn recovery_erase_ignores_bad_leaves_and_preserves_unrelated_entries() {
        let dir=std::env::temp_dir().join(format!("disc-vault-erase-{}",std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let target=dir.with_extension("outside");fs::write(&target,b"KEEP").unwrap();
        let stale=dir.join(format!(".vault-{}","a".repeat(32)));
        for error in [VaultError::MissingKey,VaultError::Format,VaultError::Permissions,VaultError::Limit] {
            let vault=Vault::open(&dir).ok().unwrap();vault.save(&synthetic()).ok().unwrap();
            assert!(matches!(Vault::erase(&dir),Err(VaultError::Busy)));drop(vault);
            match error {
                VaultError::MissingKey=>fs::remove_file(dir.join(KEY)).unwrap(),
                VaultError::Format=>fs::write(dir.join(KEY),b"bad").unwrap(),
                VaultError::Permissions=>fs::set_permissions(dir.join(DATA),fs::Permissions::from_mode(0o644)).unwrap(),
                VaultError::Limit=>fs::write(dir.join(DATA),vec![0;MAX_FILE+1]).unwrap(),
                _=>unreachable!(),
            }
            assert!(matches!(Vault::open(&dir),Err(found) if found==error));
            symlink(&target,&stale).unwrap();
            fs::write(dir.join("keep"),b"KEEP").unwrap();
            fs::write(dir.join(".vault-not-ours"),b"KEEP").unwrap();
            Vault::erase(&dir).ok().unwrap();
            assert!(!dir.join(KEY).exists()&&!dir.join(DATA).exists());
            assert!(fs::symlink_metadata(&stale).is_err());assert_eq!(fs::read(&target).unwrap(),b"KEEP");
            assert_eq!(fs::read(dir.join("keep")).unwrap(),b"KEEP");
            fs::remove_file(dir.join("keep")).unwrap();fs::remove_file(dir.join(".vault-not-ours")).unwrap();
        }
        symlink(&target,dir.join(DATA)).unwrap();fs::hard_link(&target,dir.join(KEY)).unwrap();
        Vault::erase(&dir).ok().unwrap();assert_eq!(fs::read(&target).unwrap(),b"KEEP");
        let vault=Vault::open(&dir).ok().unwrap();
        let pinned=dir.with_extension("pinned");fs::rename(&dir,&pinned).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();fs::write(dir.join(KEY),b"KEEP").unwrap();
        vault.remove().ok().unwrap();assert!(fs::read_dir(&pinned).unwrap().next().is_none());
        assert_eq!(fs::read(dir.join(KEY)).unwrap(),b"KEEP");
        fs::remove_dir_all(dir).unwrap();fs::remove_dir(pinned).unwrap();fs::remove_file(target).unwrap();
    }
    #[test]
    fn open_cleans_only_our_stale_files_and_unchanged_save_preserves_inode() {
        let dir=std::env::temp_dir().join(format!("disc-vault-resilience-{}",std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let stale=dir.join(format!(".vault-{}","a".repeat(32)));
        File::create(&stale).unwrap();fs::set_permissions(&stale,fs::Permissions::from_mode(0o600)).unwrap();
        let vault=Vault::open(&dir).ok().unwrap();assert!(!stale.exists());
        let payload=synthetic();assert!(vault.save(&payload).is_ok());
        let before=fs::metadata(dir.join(DATA)).unwrap();let bytes=fs::read(dir.join(DATA)).unwrap();
        assert!(vault.save(&payload).is_ok());
        let after=fs::metadata(dir.join(DATA)).unwrap();assert_eq!(before.ino(),after.ino());
        assert_eq!(bytes,fs::read(dir.join(DATA)).unwrap());
        let mut updated=synthetic();updated.credentials.auth_data=b"SYNTHETIC-ROTATED".to_vec();
        assert!(vault.save(&updated).is_ok());assert_ne!(before.ino(),fs::metadata(dir.join(DATA)).unwrap().ino());
        drop(vault);
        symlink(dir.join(DATA),&stale).unwrap();assert!(Vault::open_existing(&dir).is_err());
        assert!(fs::symlink_metadata(&stale).unwrap().file_type().is_symlink());
        fs::remove_file(&stale).unwrap();
        let vault=Vault::open_existing(&dir).ok().unwrap();vault.remove().ok().unwrap();fs::remove_dir(dir).unwrap();
    }
}
