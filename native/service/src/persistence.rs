//! Explicit initial-save and separate-process resume; no automatic sign-in fallback.
use crate::{
    Cancellation, Failure, Flags, Result, account, authenticate_named, bounded, catalog, flow,
    host_only, memory_session, playback,
    vault::{Commit, Payload, Vault, VaultError},
};
use librespot_core::{authentication::Credentials, config::SessionConfig, http_client::HttpClient};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use zeroize::Zeroizing;

use crate::protocol::CLIENT_ID as CLIENT;

#[derive(Default)]
pub(super) struct Stats {
    vault_loaded: bool,
    vault_saved: bool,
    vault_commit_durable: bool,
    device_grant_attempted: bool,
    stored_identity_matched: bool,
    native_username_matched: bool,
    native_authentication_complete: bool,
    credentials_encrypted: bool,
}

pub(super) fn is_mode(mode: &str) -> bool {
    matches!(
        mode,
        "--qualification-persist-initial"
            | "--qualification-resume-audio"
            | "--qualification-catalog-resume"
    )
}

impl Stats {
    pub(super) fn summary(&self, mode: &str, success: bool, state: &playback::Shared) -> Value {
        let pcm = playback::snapshot(state);
        let resume = mode != "--qualification-persist-initial";
        let qualified = success
            && self.native_authentication_complete
            && self.stored_identity_matched
            && self.native_username_matched
            && self.vault_saved
            && self.vault_commit_durable
            && self.credentials_encrypted
            && pcm.pcm_qualified();
        json!({"event":"qualification_persistence_summary",
            "mode":if resume {"cold_resume"} else {"initial_save"},"success":qualified,
            "vault_loaded":self.vault_loaded,"vault_saved":self.vault_saved,
            "vault_commit_durable":self.vault_commit_durable,"cold_process":resume,
            "device_grant_attempted":self.device_grant_attempted,
            "stored_identity_matched":self.stored_identity_matched,
            "native_username_matched":self.native_username_matched,
            "native_authentication_complete":self.native_authentication_complete,
            "metadata_accepted":pcm.metadata_accepted,"audio_key_accepted":pcm.audio_key_accepted,
            "track_changed_matched":pcm.track_changed_matched,"playing_matched":pcm.playing_matched,
            "pcm_started":pcm.pcm_started,"pcm_finite":pcm.pcm_finite,
            "pcm_nonzero":pcm.pcm_nonzero_samples>0,"pcm_qualified":pcm.pcm_qualified(),
            "credentials_encrypted":self.credentials_encrypted,"oauth_tokens_persisted":false,
            "credential_bytes_exposed":false,"pcm_files":false,"speaker_output":false,
            "pcm_samples":pcm.pcm_samples,"pcm_bytes":pcm.pcm_samples*2,
            "pcm_nonzero_samples":pcm.pcm_nonzero_samples,
            "sample_rate":playback::SAMPLE_RATE,"channels":playback::CHANNELS,
            "output_limit_seconds":8,"pcm_max_samples":playback::MAX_SAMPLES,"hardware_actions":0})
    }
}

// A timeout/cancellation during a filesystem operation is uncertain: no retry or
// rollback follows. The launcher independently checks termination and owned files.
async fn vault_operation<T: Send + 'static>(
    operation: impl FnOnce() -> std::result::Result<T, VaultError> + Send + 'static,
    cancellation: &mut Cancellation,
) -> Result<T> {
    let task = tokio::task::spawn_blocking(operation);
    tokio::select! { biased;
        _ = cancellation.as_mut() => Err(Failure::new("vault", 13)),
        result = tokio::time::timeout(Duration::from_secs(10), task) => {
            result.map_err(|_| Failure::new("vault", 13))?
                .map_err(|_| Failure::new("vault", 13))?
                .map_err(|_| Failure::new("vault", 13))
        }
    }
}

pub(super) async fn resident_restore(
    cancellation: &mut Cancellation,
    flags: &mut Flags,
) -> Result<(crate::OwnedSession, Vault, Payload)> {
    let (vault, mut original) = vault_operation(
        || {
            let vault = Vault::open_existing(Path::new("/vault"))?;
            let payload = vault.load(CLIENT, None, None)?.ok_or(VaultError::File)?;
            Ok((vault, payload))
        },
        cancellation,
    )
    .await?;
    let mut config = SessionConfig::default();
    if config.client_id != CLIENT {
        return Err(Failure::new("host_guard", 9));
    }
    config.device_id = original.device_id.clone();
    config.autoplay = Some(false);
    config.tmp_dir = "/scratch".into();
    config.tls_connector =
        Some(disc_trust::production_connector().map_err(|_| Failure::new("production_trust", 13))?);
    let session = memory_session(config.clone())?;
    let credentials = bounded(
        "cold_resume",
        75,
        authenticate_named(
            &session.0,
            std::mem::take(&mut original.credentials),
            flags,
            false,
            "cold_resume",
        ),
        cancellation,
    )
    .await?;
    let payload = Payload {
        client_id: config.client_id,
        device_id: config.device_id,
        native_username: session.0.username(),
        credentials,
    };
    if !account::valid_native_username(&payload.native_username)
        || !payload.credentials.is_reusable_spotify()
        || payload.credentials.username.as_deref() != Some(payload.native_username.as_str())
        || original.native_username != payload.native_username
        || original.client_id != payload.client_id
        || original.device_id != payload.device_id
        || session.0.device_id() != payload.device_id
        || session.0.client_id() != payload.client_id
    {
        return Err(Failure::new("cold_resume", 7));
    }
    drop(original);
    let (vault, payload, commit) = vault_operation(
        move || {
            let commit = vault.save(&payload)?;
            Ok((vault, payload, commit))
        },
        cancellation,
    )
    .await?;
    if commit != Commit::Durable {
        return Err(Failure::new("vault", 13));
    }
    Ok((session, vault, payload))
}

pub(super) async fn resident_fixture_restore(
    cancellation: &mut Cancellation,
) -> Result<(Vault, Payload)> {
    vault_operation(
        || {
            let vault = Vault::open_existing(Path::new("/vault"))?;
            let payload = vault.load(CLIENT, None, None)?.ok_or(VaultError::File)?;
            if payload.device_id != "01234567-89ab-4cde-8fab-0123456789ab"
                || payload.native_username != "SYNTHETIC-VAULT-USER"
                || payload.credentials.auth_data != b"SYNTHETIC-VAULT-CREDENTIALS"
            {
                return Err(VaultError::Identity);
            }
            Ok((vault, payload))
        },
        cancellation,
    )
    .await
}

pub(super) async fn resident_erase(vault: Vault, cancellation: &mut Cancellation) -> Result<()> {
    vault_operation(move || vault.remove(), cancellation).await
}

pub(super) async fn run(
    mode: &str,
    stats: &mut Stats,
    flow_stats: &mut flow::Stats,
    flags: &mut Flags,
    state: &playback::Shared,
) -> Result<()> {
    host_only(false)?;
    unsafe {
        libc::umask(0o077);
    }
    let resume = mode != "--qualification-persist-initial";
    let phase = if resume {
        "cold_resume"
    } else {
        "persistent_initial"
    };
    let mut cancellation: Cancellation = Box::pin(tokio::signal::ctrl_c());
    let mut config = SessionConfig::default();
    if config.client_id != CLIENT {
        return Err(Failure::new("host_guard", 9));
    }
    config.autoplay = Some(false);
    config.tmp_dir = "/scratch".into();
    let tls =
        disc_trust::production_connector().map_err(|_| Failure::new("production_trust", 13))?;
    config.tls_connector = Some(tls.clone());

    // Only the resume path opens existing encrypted credentials before networking.
    // One pinned directory/lock owner remains alive through renewed durable save.
    let restored = if resume {
        let (vault, payload) = vault_operation(
            || {
                let vault = Vault::open_existing(Path::new("/vault"))?;
                let payload = vault.load(CLIENT, None, None)?.ok_or(VaultError::File)?;
                Ok((vault, payload))
            },
            &mut cancellation,
        )
        .await?;
        config.device_id = payload.device_id.clone();
        stats.vault_loaded = true;
        stats.credentials_encrypted = true;
        Some((vault, payload))
    } else {
        None
    };
    let mut restored = restored;
    let session = memory_session(config.clone())?;
    let credentials = if let Some((_, payload)) = &mut restored {
        std::mem::take(&mut payload.credentials)
    } else {
        let http = HttpClient::with_tls(None, tls);
        stats.device_grant_attempted = true;
        let mut tokens = bounded(
            "device_poll",
            240,
            flow::receive_token(&http, &config.client_id, false, flow_stats),
            &mut cancellation,
        )
        .await?;
        librespot_core::disc_println!(
            "{}",
            json!({"event":"qualification_device_token_received","phase":phase})
        );
        let credentials = Credentials::with_access_token(std::mem::take(&mut *tokens.access_token));
        drop(tokens);
        credentials
    };
    let credentials = bounded(
        phase,
        75,
        authenticate_named(&session.0, credentials, flags, false, phase),
        &mut cancellation,
    )
    .await?;
    // Payload immediately owns the returned reusable credentials, including all
    // identity-refusal paths. Its frozen Drop wipes the username and auth bytes.
    let payload = Payload {
        client_id: config.client_id.clone(),
        device_id: config.device_id.clone(),
        native_username: session.0.username(),
        credentials,
    };
    let native_client = session.0.client_id();
    if !payload.credentials.is_reusable_spotify()
        || !account::valid_native_username(&payload.native_username)
        || payload.credentials.username.as_deref() != Some(payload.native_username.as_str())
        || payload.device_id != session.0.device_id()
        || payload.client_id != native_client
    {
        return Err(Failure::new(phase, 7));
    }
    if let Some((_, original)) = &restored {
        let actual_name = Zeroizing::new(session.0.username());
        if original.client_id != payload.client_id
            || original.device_id != payload.device_id
            || original.native_username != *actual_name
        {
            return Err(Failure::new(phase, 7));
        }
    }
    stats.stored_identity_matched = true;
    stats.native_username_matched = true;
    stats.native_authentication_complete = flags.client_token_accepted
        && flags.ap_accepted
        && flags.login5_accepted
        && flags.cache_has_validated_reusable_credentials;
    if mode == "--qualification-catalog-resume" {
        catalog::probe(&session.0, &mut cancellation).await?;
    }
    playback::probe(&session.0, state, &mut cancellation).await?;
    drop(session);

    let vault = if let Some((vault, original)) = restored.take() {
        drop(original);
        vault
    } else {
        vault_operation(
            || {
                let vault = Vault::open(Path::new("/vault"))?;
                // Initial enrollment must never replace an existing account envelope.
                if vault.load(CLIENT, None, None)?.is_some() {
                    return Err(VaultError::Identity);
                }
                Ok(vault)
            },
            &mut cancellation,
        )
        .await?
    };
    let commit = vault_operation(move || vault.save(&payload), &mut cancellation).await?;
    stats.vault_saved = true;
    stats.credentials_encrypted = true;
    stats.vault_commit_durable = commit == Commit::Durable;
    if commit != Commit::Durable {
        return Err(Failure::new("vault", 13));
    }
    Ok(())
}

#[test]
fn cold_resume_needs_a_durable_commit_even_when_audio_passes() {
    let state = playback::Shared::default();
    {
        let mut audio = state.lock().unwrap();
        audio.metadata_accepted = true;
        audio.audio_key_accepted = true;
        audio.track_changed_matched = true;
        audio.playing_matched = true;
        audio.pcm_started = true;
        audio.pcm_samples = playback::SAMPLE_RATE * playback::CHANNELS;
        audio.pcm_nonzero_samples = 1;
    }
    let mut stats = Stats {
        vault_loaded: true,
        vault_saved: true,
        stored_identity_matched: true,
        native_username_matched: true,
        native_authentication_complete: true,
        credentials_encrypted: true,
        ..Stats::default()
    };
    let mode = "--qualification-resume-audio";
    assert_eq!(stats.summary(mode, true, &state)["success"], false);
    stats.vault_commit_durable = true;
    assert_eq!(stats.summary(mode, true, &state)["success"], true);
}
