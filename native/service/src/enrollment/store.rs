//! Enrollment owns each blocking vault operation until completion, even on timeout.
use super::CLIENT;
use crate::{Failure, Result, vault::{Payload, Vault, VaultError}};
use std::{
    fs::{self, OpenOptions},
    os::{fd::AsRawFd, unix::fs::{MetadataExt, OpenOptionsExt}},
    time::Duration,
};

fn store_entries(directory: &std::fs::File) -> std::result::Result<(), VaultError> {
    let entries = fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd()))
        .map_err(|_| VaultError::Directory)?;
    let mut count = 0;
    for entry in entries {
        count += 1;
        if count > 2 {
            return Err(VaultError::Format);
        }
        let entry = entry.map_err(|_| VaultError::Directory)?;
        let name = entry.file_name();
        if name != "key.bin" && name != "credentials.vault" {
            return Err(VaultError::Format);
        }
        let info = fs::symlink_metadata(entry.path()).map_err(|_| VaultError::File)?;
        if !info.is_file()
            || info.uid() != unsafe { libc::geteuid() }
            || info.mode() & 0o7777 != 0o600
            || info.nlink() != 1
        {
            return Err(VaultError::Permissions);
        }
        if (name == "key.bin" && info.len() != 32)
            || (name == "credentials.vault" && !(40..=24616).contains(&info.len()))
        {
            return Err(VaultError::Limit);
        }
    }
    Ok(())
}
fn checked_directory() -> std::result::Result<(fs::File, fs::Metadata), VaultError> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(crate::service_config::vault_dir())
        .map_err(|_| VaultError::Directory)?;
    let info = directory.metadata().map_err(|_| VaultError::Directory)?;
    if !info.is_dir() || info.uid() != unsafe { libc::geteuid() } || info.mode() & 0o7777 != 0o700 {
        return Err(VaultError::Permissions);
    }
    Ok((directory, info))
}

pub(super) fn open_store() -> std::result::Result<(Vault, Option<Payload>), VaultError> {
    let (directory, info) = checked_directory()?;
    let vault = Vault::open(crate::service_config::vault_dir())?;
    let current = fs::symlink_metadata(crate::service_config::vault_dir())
        .map_err(|_| VaultError::Directory)?;
    if (info.dev(), info.ino()) != (current.dev(), current.ino()) {
        return Err(VaultError::Directory);
    }
    store_entries(&directory)?;
    let payload = vault.load(CLIENT, None, None)?;
    Ok((vault, payload))
}
pub(super) fn validated_empty(vault: Vault) -> std::result::Result<Vault, VaultError> {
    let (directory, _) = checked_directory()?;
    store_entries(&directory)?;
    if vault.load(CLIENT, None, None)?.is_some() {
        return Err(VaultError::Identity);
    }
    Ok(vault)
}
pub(super) struct FsOutcome<T> {
    pub(super) value: std::result::Result<T, VaultError>,
    pub(super) uncertain: bool,
}
pub(super) async fn owned_fs<T: Send + 'static>(
    operation: impl FnOnce() -> std::result::Result<T, VaultError> + Send + 'static,
) -> Result<FsOutcome<T>> {
    owned_fs_until(operation, Duration::from_secs(10)).await
}
pub(super) async fn owned_fs_until<T: Send + 'static>(
    operation: impl FnOnce() -> std::result::Result<T, VaultError> + Send + 'static,
    limit: Duration,
) -> Result<FsOutcome<T>> {
    let mut task = tokio::task::spawn_blocking(operation);
    let (joined, uncertain) = tokio::select! {
        result=&mut task=>(result,false),
        _=tokio::time::sleep(limit)=>(task.await,true),
    };
    // Never detach a filesystem task or release its captured Vault while its result is unknown.
    Ok(FsOutcome {
        value: joined.map_err(|_| Failure::new("enrollment_vault", 13))?,
        uncertain,
    })
}
