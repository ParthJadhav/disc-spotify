//! disc-resident-service: the Spotify player service the UI talks to over the catalog socket (`--resident-service`),
//! plus the retained `--fixture-*` / `--qualification-*` research entry points (native/README.md).
mod diagnostics;
mod dscp_wire;
use diagnostics::RecoveryReason;
mod account;
mod audio_transport;
mod catalog;
mod catalog_socket;
mod completion_fixtures;
mod strict_ogg_fixtures;
mod controller;
mod enrollment;
mod entropy_ready;
mod entropy_fixtures;
mod flow;
mod managed_audio;
mod metadata_wire;
mod native_player;
mod pacing;
mod pcm_conversion_fixtures;
mod persistence;
mod playback;
mod protocol;
mod resident_player;
mod service;
mod service_config;
mod startup;
mod vault;
use librespot_core::{
    authentication::Credentials, cache::Cache, config::SessionConfig, http_client::HttpClient,
    session::Session,
};
use serde_json::json;
use std::{future::Future, path::Path, pin::Pin, time::Duration};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Failure>;
type Cancellation = Pin<Box<dyn Future<Output = std::io::Result<()>>>>;

struct Failure {
    phase: &'static str,
    kind: i32,
    saved_auth_retry: bool,
    auth_reason: Option<&'static str>,
    retry_after: Duration,
    recovery_reason: RecoveryReason,
}
impl Failure {
    fn new(phase: &'static str, kind: i32) -> Self {
        Self { phase, kind, saved_auth_retry: matches!(kind,4|14) && Self::auth_phase(phase),
            auth_reason: if matches!(kind,7|16)&&Self::auth_phase(phase){Some("credentials_refused")}else{None}, retry_after: Duration::ZERO, recovery_reason: if phase=="session_invalidated" {RecoveryReason::SessionLost}else if kind==4 {RecoveryReason::Unreachable}else{RecoveryReason::Unknown} }
    }
    fn core(phase: &'static str, error: librespot_core::Error) -> Self {
        use librespot_core::{ApAuthenticationError as AuthenticationError, http_client::HttpClientError};
        use librespot_protocol::keyexchange::ErrorCode;
        let recovery_reason=match librespot_core::http_client::diagnostic_reason(error.error.as_ref()) {
            "clock"=>RecoveryReason::Clock,"dns"=>RecoveryReason::Dns,"unreachable"=>RecoveryReason::Unreachable,
            _=>match error.kind as i32 {4=>RecoveryReason::Unreachable,15=>RecoveryReason::ServerError,_=>RecoveryReason::Unknown},
        };
        let mut recovery_reason=recovery_reason;
        let kind=error.kind as i32;
        let mut transient=matches!(kind,4|14);
        let mut refusal=false;
        let mut auth_reason=None;
        let mut retry_after=Duration::ZERO;
        let mut cause:Option<&(dyn std::error::Error+'static)>=Some(error.error.as_ref());
        while let Some(current)=cause {
            if current.is::<serde_json::Error>() || current.is::<protobuf::Error>() {
                recovery_reason=RecoveryReason::ServerError;transient=true;
            }
            if let Some(http)=current.downcast_ref::<HttpClientError>() {
                match http {
                    HttpClientError::StatusCode(code)=>{
                        recovery_reason=if code.is_server_error(){RecoveryReason::ServerError}else if code.as_u16()==429{RecoveryReason::RateLimited}else if code.as_u16()==408{RecoveryReason::Unreachable}else{recovery_reason};
                        transient=code.is_server_error() || code.as_u16()==429 || matches!(code.as_u16(),408);
                        auth_reason=match code.as_u16() {401|403=>Some("credentials_refused"),402=>Some("premium_required"),451=>Some("authentication_failed"),_=>None};
                        refusal=auth_reason.is_some();
                    },
                    HttpClientError::RateLimited { retry_after:wait }=>{transient=true;retry_after=*wait;recovery_reason=RecoveryReason::RateLimited;},
                }
            }
            if let Some(AuthenticationError::LoginFailed(code))=current.downcast_ref::<AuthenticationError>() {
                auth_reason=Some(match code {
                    ErrorCode::PremiumAccountRequired=>"premium_required",
                    ErrorCode::ApplicationBanned=>"client_banned",
                    _=>"credentials_refused",
                });
                refusal=true;
                if matches!(code,ErrorCode::TryAnotherAP) {refusal=false;transient=true;auth_reason=None;}
            }
            if let Some(io)=current.downcast_ref::<std::io::Error>() {
                transient |= matches!(io.kind(),std::io::ErrorKind::ConnectionReset|std::io::ErrorKind::ConnectionAborted
                    |std::io::ErrorKind::UnexpectedEof|std::io::ErrorKind::TimedOut|std::io::ErrorKind::BrokenPipe
                    |std::io::ErrorKind::NotConnected|std::io::ErrorKind::ConnectionRefused)
                    || matches!(io.raw_os_error(),Some(libc::ENETUNREACH|libc::EHOSTUNREACH));
            }
            if let Some(http)=current.downcast_ref::<hyper::Error>() {
                if http.is_parse() || http.is_parse_status() {recovery_reason=RecoveryReason::ServerError;transient=true;}
                transient |= http.is_incomplete_message() || http.is_closed() || http.is_timeout() || http.is_body_write_aborted();
            }
            cause=current.source();
        }
        if auth_reason.is_none() && matches!(kind,7|16) {auth_reason=Some("credentials_refused");}
        Self {phase,kind,saved_auth_retry:!refusal && transient && Self::auth_phase(phase),auth_reason,retry_after,recovery_reason}
    }
    fn playback_reason(&self)->&'static str {
        if self.phase=="track_unavailable" {"unavailable"}
        else if self.phase=="session_invalidated" || self.recovery_reason!=RecoveryReason::Unknown {"network"}
        else {"unknown"}
    }
    fn auth_phase(phase:&str)->bool {
        matches!(phase,"client_token"|"access_point"|"login5"|"enrollment_auth"|"cold_resume"|"session_recovery")
    }
}

#[derive(Default)]
struct Flags {
    client_token_accepted: bool,
    ap_accepted: bool,
    login5_accepted: bool,
    cache_has_validated_reusable_credentials: bool,
    reconnect_client_token_accepted: bool,
    reconnect_ap_accepted: bool,
    reconnect_login5_accepted: bool,
    reconnect_cache_has_validated_reusable_credentials: bool,
}

struct OwnedSession(Session);
impl Drop for OwnedSession {
    fn drop(&mut self) {
        self.0.shutdown();
    }
}

fn host_only(fixture: bool) -> Result<()> {
    if !cfg!(target_os = "linux") {
        return Err(Failure::new("host_guard", 9));
    }
    let read = |path| std::fs::read_to_string(path).map_err(|_| Failure::new("host_guard", 13));
    let kernel = read("/proc/sys/kernel/osrelease")?;
    let major = kernel
        .split('.')
        .next()
        .and_then(|value| value.parse::<u32>().ok());
    let cpu = read("/proc/cpuinfo")?;
    let arm64 = cpu.lines().any(|line| {
        line.starts_with("CPU architecture")
            && line
                .split(':')
                .nth(1)
                .is_some_and(|value| value.trim() == "8")
    });
    if !major.is_some_and(|value| value >= 5)
        || !(arm64 || cpu.contains("GenuineIntel") || cpu.contains("AuthenticAMD"))
    {
        return Err(Failure::new("host_guard", 9));
    }
    let status = read("/proc/self/status")?;
    let value = |key: &str| {
        status.lines().find_map(|line| {
            let (field, value) = line.split_once(':')?;
            (field == key).then_some(value.trim())
        })
    };
    if value("CapEff").and_then(|value| u64::from_str_radix(value, 16).ok()) != Some(0)
        || value("NoNewPrivs") != Some("1")
    {
        return Err(Failure::new("host_guard", 7));
    }
    if fixture {
        let interfaces = std::fs::read_dir("/sys/class/net")
            .map_err(|_| Failure::new("host_guard", 13))?
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|_| Failure::new("host_guard", 13))?;
        if interfaces.len() != 1 || interfaces[0].file_name() != "lo" {
            return Err(Failure::new("host_guard", 7));
        }
    }
    Ok(())
}

async fn bounded<T>(
    phase: &'static str,
    seconds: u64,
    operation: impl Future<Output = Result<T>>,
    cancellation: &mut Cancellation,
) -> Result<T> {
    tokio::select! { biased;
        _ = cancellation.as_mut() => Err(Failure::new(phase, 1)),
        result = tokio::time::timeout(Duration::from_secs(seconds), operation) => result.map_err(|_| Failure::new(phase, 4))?,
    }
}

fn memory_session(config: SessionConfig) -> Result<OwnedSession> {
    let cache = Cache::new(None::<&Path>, None, None, None)
        .map_err(|error| Failure::core("memory_cache", error))?
        .with_memory_credentials();
    Ok(OwnedSession(Session::new(config, Some(cache))))
}

async fn authenticate(
    session: &Session,
    credentials: Credentials,
    flags: &mut Flags,
    reconnect: bool,
) -> Result<Credentials> {
    let phase = if reconnect {
        "memory_reconnect"
    } else {
        "device_initial"
    };
    authenticate_named(session, credentials, flags, reconnect, phase).await
}

async fn authenticate_named(
    session: &Session,
    credentials: Credentials,
    flags: &mut Flags,
    reconnect: bool,
    phase: &'static str,
) -> Result<Credentials> {
    let mut credentials = persistence::OwnedCredentials::new(credentials);
    drop(
        session
            .spclient()
            .client_token()
            .await
            .map_err(|error| Failure::core("client_token", error))?,
    );
    if reconnect {
        flags.reconnect_client_token_accepted = true;
    } else {
        flags.client_token_accepted = true;
    }
    librespot_core::disc_println!(
        "{}",
        json!({"event":"qualification_client_token_accepted","phase":phase})
    );
    session
        .connect(credentials.take(), true)
        .await
        .map_err(|error| Failure::core("access_point", error))?;
    if reconnect {
        flags.reconnect_ap_accepted = true;
    } else {
        flags.ap_accepted = true;
    }
    librespot_core::disc_println!(
        "{}",
        json!({"event":"qualification_ap_accepted","phase":phase})
    );
    let stored = session
        .cache()
        .and_then(|cache| cache.credentials())
        .filter(Credentials::is_reusable_spotify)
        .ok_or_else(|| Failure::new("validated_reusable_credentials", 9))?;
    let mut stored = persistence::OwnedCredentials::new(stored);
    if reconnect {
        flags.reconnect_cache_has_validated_reusable_credentials = true;
    } else {
        flags.cache_has_validated_reusable_credentials = true;
    }
    drop(
        session
            .login5()
            .auth_token()
            .await
            .map_err(|error| Failure::core("login5", error))?,
    );
    if reconnect {
        flags.reconnect_login5_accepted = true;
    } else {
        flags.login5_accepted = true;
    }
    librespot_core::disc_println!(
        "{}",
        json!({"event":"qualification_login5_accepted","phase":phase})
    );
    Ok(stored.take())
}

async fn run(
    mode: &str,
    stats: &mut flow::Stats,
    flags: &mut Flags,
    parser_checks: &mut u32,
    account_flags: &mut account::Flags,
    playback_state: &playback::Shared,
    metadata_stats: &mut metadata_wire::Stats,
) -> Result<()> {
    let metadata_only = mode == "--qualification-metadata-run";
    let initial_audio = mode == "--qualification-initial-audio-run";
    let audio_only = mode == "--qualification-audio-run" || initial_audio || metadata_only;
    let fixture = !matches!(
        mode,
        "--qualification-run"
            | "--qualification-audio-run"
            | "--qualification-initial-audio-run"
            | "--qualification-metadata-run"
    );
    host_only(fixture)?;
    unsafe {
        libc::umask(0o077);
    }
    if let Some(vault_mode) = mode.strip_prefix("--fixture-vault-") {
        *parser_checks = vault::fixture(vault_mode).map_err(|_| Failure::new("fixture", 13))?;
        return Ok(());
    }
    if mode == "--fixture-private-export" {
        return flow::fixture_private_export();
    }
    if mode == "--fixture-metadata" {
        *parser_checks = metadata_wire::fixture_checks()?;
        return Ok(());
    }
    if mode == "--fixture-catalog" {
        *parser_checks = catalog::fixture_checks()?;
        return Ok(());
    }
    if mode == "--fixture-playback" {
        *parser_checks = librespot_core::audio_key::fixture_checks()
            .map_err(|error| Failure::core("fixture", error))?
            + librespot_playback::player::audio_key_fixture_checks()
                .map_err(|error| Failure::core("fixture", error))?
            + playback::fixture_checks()?
            + account::fixture_checks()?
            + librespot_core::spclient::audio_files::fixture_checks()
                .map_err(|error| Failure::core("fixture", error))?
            + librespot_metadata::audio::item::audio_files_fixture_checks()
                .map_err(|error| Failure::core("fixture", error))?;
        return Ok(());
    }
    let mut config = SessionConfig::default();
    if config.client_id != protocol::CLIENT_ID {
        return Err(Failure::new("host_guard", 9));
    }
    config.autoplay = Some(false);
    config.tmp_dir = std::path::PathBuf::from("/scratch");
    let tls =
        disc_trust::production_connector().map_err(|_| Failure::new("production_trust", 13))?;
    config.tls_connector = Some(tls.clone());
    let http = HttpClient::with_tls(None, tls);
    let mut cancellation: Cancellation = Box::pin(tokio::signal::ctrl_c());
    if fixture {
        *parser_checks = flow::fixture_parser_checks()?;
        librespot_core::disc_println!(
            "{}",
            json!({"event":"fixture_device_flow_ready","port":37383,
            "interval_scale_millis":100,"flow_deadline_seconds":8,"http_deadline_seconds":3,
            "private_export_attempted":false,"external_network_actions":0})
        );
    }
    let mut tokens = bounded(
        "device_poll",
        if fixture { 8 } else { 240 },
        flow::receive_token(&http, &config.client_id, fixture, stats),
        &mut cancellation,
    )
    .await?;
    if fixture {
        drop(tokens);
        return Ok(());
    }
    librespot_core::disc_println!(
        "{}",
        json!({"event":"qualification_device_token_received","phase":"device_initial"})
    );
    let grant_account = if audio_only {
        None
    } else {
        let identity = bounded(
            "grant_profile",
            5,
            account::bearer_profile(&http, &tokens.access_token, "grant_profile"),
            &mut cancellation,
        )
        .await?;
        account_flags.grant_profile_accepted = true;
        Some(identity)
    };
    let access_token = std::mem::take(&mut *tokens.access_token);
    let credentials = Credentials::with_access_token(access_token);
    drop(tokens); // Drop/zeroize refresh token and other owned token state before AP use.
    let initial = memory_session(config.clone())?;
    let stored = bounded(
        "initial_protocol",
        75,
        authenticate(&initial.0, credentials, flags, false),
        &mut cancellation,
    )
    .await?;
    let initial_username = Zeroizing::new(initial.0.username());
    if !account::valid_native_username(&initial_username) {
        return Err(Failure::new("account_agreement", 3));
    }
    if initial_audio {
        librespot_core::disc_println!(
            "{}",
            json!({"event":"qualification_audio_session","phase":"device_initial"})
        );
        // Keep the validated reusable credentials and zeroizing username owned until this
        // initial-session probe completes. An error returns before any reconnect attempt.
        playback::probe(&initial.0, playback_state, &mut cancellation).await?;
    }
    drop(initial);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let reconnect = memory_session(config)?;
    let renewed = bounded(
        "reconnect_protocol",
        75,
        authenticate(&reconnect.0, stored, flags, true),
        &mut cancellation,
    )
    .await?;
    drop(renewed);
    let reconnect_username = Zeroizing::new(reconnect.0.username());
    if !account::valid_native_username(&reconnect_username) {
        return Err(Failure::new("account_agreement", 3));
    }
    if *initial_username != *reconnect_username {
        return Err(Failure::new("account_agreement", 7));
    }
    account_flags.native_username_stable = true;
    drop(initial_username);
    drop(reconnect_username);
    if let Some(grant_account) = grant_account {
        let native_account = bounded(
            "native_profile",
            5,
            account::native_profile(&reconnect.0),
            &mut cancellation,
        )
        .await?;
        account_flags.native_profile_accepted = true;
        if *grant_account != *native_account {
            return Err(Failure::new("account_agreement", 7));
        }
        account_flags.grant_native_account_agreement = true;
        drop(grant_account);
        drop(native_account);
    }
    if metadata_only {
        bounded(
            "metadata_wire",
            10,
            metadata_wire::probe(&reconnect.0, metadata_stats),
            &mut cancellation,
        )
        .await?;
    } else if !initial_audio {
        playback::probe(&reconnect.0, playback_state, &mut cancellation).await?;
    }
    drop(reconnect);
    tokio::time::sleep(Duration::from_millis(100)).await;
    Ok(())
}

mod fp_mode;

fn main() {
    let _=diagnostics::process_uptime_ms();
    fp_mode::check();
    // This is the sole scripted bypass. It cannot create a production Ready
    // permit and retains the existing modern-host/capability/loopback guard.
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|mode| mode == "--fixture-entropy-ready") {
        let result = if args.next().is_some() {
            Err(Failure::new("arguments", 3))
        } else {
            host_only(true).and_then(|()| entropy_fixtures::checks())
        };
        match result {
            Ok(proof) => {
                let mut summary = json!({"event":"resident_entropy_ready_fixture_summary",
                    "success":true,"fixture_only":true,"hardware_actions":0});
                let Some(fields) = serde_json::to_value(proof).ok()
                    .and_then(|value| value.as_object().cloned()) else {
                    librespot_core::disc_println!("{}", json!({"event":"resident_entropy_ready_fixture_failed",
                        "phase":"entropy_fixture","kind":9,"hardware_actions":0}));
                    std::process::exit(1);
                };
                summary.as_object_mut().expect("fixed summary object").extend(fields);
                librespot_core::disc_println!("{}", summary);
                return;
            }
            Err(error) => {
                librespot_core::disc_println!("{}", json!({"event":"resident_entropy_ready_fixture_failed",
                    "phase":error.phase,"kind":error.kind,"hardware_actions":0}));
                std::process::exit(1);
            }
        }
    }
    if let Err(error) = startup::run(async_dispatch) {
        let (phase, kind) = error.diagnostic();
        librespot_core::disc_println!("{}", json!({"event":"resident_startup_failed","status":"STARTUP_REFUSED",
            "phase":phase,"kind":kind,"hardware_actions":0}));
        std::process::exit(1);
    }
}

async fn async_dispatch() {
    let mut words = std::env::args().skip(1);
    let mode = words.next().unwrap_or_default();
    if mode == "--fixture-pcm-conversion" || mode == "--benchmark-pcm-conversion" {
        let timing = mode == "--benchmark-pcm-conversion";
        let result = (|| -> Result<serde_json::Value> {
            host_only(true)?;
            if words.next().is_some() { return Err(Failure::new("arguments", 3)); }
            let proof = if timing {
                serde_json::to_value(pcm_conversion_fixtures::timing().map_err(|_|Failure::new("pcm_conversion",9))?)
            } else {
                serde_json::to_value(pcm_conversion_fixtures::checks().map_err(|_|Failure::new("pcm_conversion",9))?)
            }.map_err(|_|Failure::new("pcm_conversion",9))?;
            Ok(proof)
        })();
        let proof = match result {
            Ok(proof) => proof,
            Err(error) => {
                librespot_core::disc_println!("{}", json!({"event":"resident_pcm_conversion_failed","phase":error.phase,
                    "kind":error.kind,"hardware_actions":0}));
                std::process::exit(1);
            }
        };
        let mut summary = json!({"event":if timing {"resident_pcm_conversion_timing_summary"} else {"resident_pcm_conversion_fixture_summary"},
            "success":true,"fixture_only":true,"production_profile":true,"host_simulation_only":true,
            "all_owners_joined":true,"real_pcm_used":false,"real_authentication":false,
            "hardware_performance_qualified":false,"hardware_use_allowed":false,"hardware_actions":0});
        match proof.as_object() {
            Some(fields) => summary.as_object_mut().expect("summary object").extend(fields.clone()),
            None => std::process::exit(1),
        }
        librespot_core::disc_println!("{}",summary);
        return;
    }
    if mode == "--fixture-strict-ogg" {
        let result = async {
            host_only(true)?;
            let raw = words.next().ok_or_else(|| Failure::new("arguments", 3))?;
            if words.next().is_some() { return Err(Failure::new("arguments", 3)); }
            let path = std::path::PathBuf::from(raw);
            use std::path::Component;
            let rebuilt: std::path::PathBuf = path.components().collect();
            if !path.is_absolute() || rebuilt.as_os_str() != path.as_os_str()
                || path.as_os_str().as_encoded_bytes().contains(&0)
                || path.components().any(|part| matches!(part, Component::ParentDir | Component::CurDir | Component::Prefix(_)))
            { return Err(Failure::new("strict_ogg_fixture", 3)); }
            let mut current = std::path::PathBuf::new();
            for part in path.components() {
                current.push(part);
                if std::fs::symlink_metadata(&current).map_err(|_| Failure::new("strict_ogg_fixture", 7))?.file_type().is_symlink()
                { return Err(Failure::new("strict_ogg_fixture", 7)); }
            }
            strict_ogg_fixtures::checks(&path).await
        }.await;
        let proof = match result {
            Ok(proof) => proof,
            Err(error) => {
                librespot_core::disc_println!("{}", json!({"event":"resident_strict_ogg_fixture_failed", "phase":error.phase,
                    "kind":error.kind,"hardware_actions":0}));
                std::process::exit(1);
            }
        };
        let mut summary = json!({"event":"resident_strict_ogg_fixture_summary","success":true,
            "fixture_only":true,"generated_encoded_audio":true,"production_strict_decoder_exercised":true,
            "production_player_poll_exercised":true,"production_helper_sink_exercised":true,"all_owners_joined":true,
            "decoder_integrity_verified":false,"clean_decoder_eof_qualified":false,"full_song_playback_qualified":false,
            "real_authentication":false,"real_spotify_pcm_qualified":false,"pcm_files":false,
            "private_store_access":false,"speaker_output":false,"external_network_actions":0,"hardware_actions":0});
        let counts = match serde_json::to_value(&proof).ok().and_then(|v| v.as_object().cloned()) {
            Some(counts) => counts,
            None => { std::process::exit(1); }
        };
        summary.as_object_mut().expect("summary object").extend(counts);
        librespot_core::disc_println!("{}",summary);
        return;
    }
    if mode == "--fixture-native-completion" {
        let result = async {
            host_only(true)?;
            let raw = words.next().ok_or_else(|| Failure::new("arguments", 3))?;
            if words.next().is_some() { return Err(Failure::new("arguments", 3)); }
            let path = std::path::PathBuf::from(raw);
            use std::path::Component;
            let rebuilt: std::path::PathBuf = path.components().collect();
            if !path.is_absolute() || rebuilt.as_os_str() != path.as_os_str()
                || path.as_os_str().as_encoded_bytes().contains(&0)
                || path.components().any(|part| matches!(part, Component::ParentDir | Component::CurDir | Component::Prefix(_)))
            { return Err(Failure::new("completion_fixture", 3)); }
            let mut current = std::path::PathBuf::new();
            for part in path.components() {
                current.push(part);
                if std::fs::symlink_metadata(&current).map_err(|_| Failure::new("completion_fixture", 7))?.file_type().is_symlink()
                { return Err(Failure::new("completion_fixture", 7)); }
            }
            completion_fixtures::checks(&path).await
        }.await;
        let proof = match result {
            Ok(proof) => proof,
            Err(error) => {
                librespot_core::disc_println!("{}", json!({"event":"resident_native_completion_fixture_failed", "phase":error.phase,
                    "kind":error.kind,"hardware_actions":0}));
                std::process::exit(1);
            }
        };
        let mut summary = json!({"event":"resident_native_completion_fixture_summary","success":true,
            "fixture_only":true,"scripted_decoder":true,"generated_pcm_only":true,
            "production_player_poll_exercised":true,"production_helper_sink_exercised":true,"all_owners_joined":true,
            "decoder_integrity_verified":false,"clean_decoder_eof_qualified":false,"full_song_playback_qualified":false});
        let scope = json!({"real_authentication":false,"real_spotify_pcm_qualified":false,"pcm_files":false,
            "private_store_access":false,"speaker_output":false,"external_network_actions":0,"hardware_actions":0});
        if let (Some(target),Some(fields),Some(counts)) = (summary.as_object_mut(),scope.as_object(),
            serde_json::to_value(&proof).ok().and_then(|v| v.as_object().cloned())) {
            target.extend(fields.clone());target.extend(counts);
        } else {
            librespot_core::disc_println!("{}",json!({"event":"resident_native_completion_fixture_failed","phase":"completion_fixture","kind":9,"hardware_actions":0}));
            std::process::exit(1);
        }
        librespot_core::disc_println!("{summary}");
        return;
    }
    if mode == "--fixture-pacing-clock" {
        let mut proof = native_player::PacingClockProof::default();
        let result = (|| {
            host_only(true)?;
            let raw = words.next().ok_or_else(|| Failure::new("arguments", 3))?;
            if words.next().is_some() {
                return Err(Failure::new("arguments", 3));
            }
            let path = std::path::PathBuf::from(raw);
            use std::path::Component;
            let rebuilt: std::path::PathBuf = path.components().collect();
            if !path.is_absolute()
                || rebuilt.as_os_str() != path.as_os_str()
                || path.as_os_str().as_encoded_bytes().contains(&0)
                || path.components().any(|part| {
                    matches!(
                        part,
                        Component::ParentDir | Component::CurDir | Component::Prefix(_)
                    )
                })
            {
                return Err(Failure::new("pacing_clock_fixture", 3));
            }
            let mut current = std::path::PathBuf::new();
            for part in path.components() {
                current.push(part);
                let metadata = std::fs::symlink_metadata(&current)
                    .map_err(|_| Failure::new("pacing_clock_fixture", 7))?;
                if metadata.file_type().is_symlink() {
                    return Err(Failure::new("pacing_clock_fixture", 7));
                }
            }
            proof = native_player::pacing_clock_fixture_checks(&path)
                .map_err(|_| Failure::new("pacing_clock_fixture", 9))?;
            Ok::<(), Failure>(())
        })();
        if let Err(error) = &result {
            librespot_core::disc_println!("{}", json!({"event":"resident_pacing_clock_fixture_failed","phase":error.phase,"kind":error.kind,"hardware_actions":0}));
            std::process::exit(1);
        }
        librespot_core::disc_println!("{}", json!({"event":"resident_pacing_clock_fixture_summary",
            "success":result.is_ok(),"fixture_only":true,"production_sink_path_exercised":result.is_ok(),
            "generated_pcm":true,"checks":proof.checks,"packets":proof.packets,"samples":proof.samples,
            "nonzero":proof.nonzero,"starts":proof.starts,"stops":proof.stops,"pause_hold_ms":proof.pause_hold_ms,
            "elapsed_ms":proof.elapsed_ms,"first_stream_elapsed_ms":proof.first_stream_elapsed_ms,"content_ms":proof.content_ms,"sink_running":false,"sink_failed":false,
            "stop_acknowledged":result.is_ok(),"all_pcm_acknowledged":result.is_ok(),"pcm_files":false,
            "real_authentication":false,"real_audio_decode":false,"speaker_output":false,"hardware_actions":0}));
        return;
    }
    if mode == "--fixture-logout-state" {
        let result=async {
            if words.next().is_some(){return Err(Failure::new("arguments",3));}
            host_only(true)?;
            enrollment::logout_state_fixture_checks().await
        }.await;
        match result {
            Ok(summary)=>librespot_core::disc_println!("{}",summary),
            Err(error)=>{
                librespot_core::disc_println!("{}",json!({"event":"resident_logout_state_fixture_summary","success":false,
                    "fixture_only":true,"phase":error.phase,"kind":error.kind,"hardware_actions":0,
                    "account_content_exposed":false,"credential_bytes_exposed":false,"pcm_files":false}));
                std::process::exit(1);
            },
        }
        return;
    }
    if mode == "--fixture-catalog-paging" {
        let result=async {
            if words.next().is_some(){return Err(Failure::new("arguments",3));}
            host_only(true)?;
            enrollment::catalog_paging_fixture_checks().await
        }.await;
        match result {
            Ok(summary)=>librespot_core::disc_println!("{}",summary),
            Err(error)=>{
                librespot_core::disc_println!("{}",json!({"event":"resident_catalog_paging_fixture_summary","success":false,"fixture_only":true,
                    "phase":error.phase,"kind":error.kind,"hardware_actions":0,"account_content_exposed":false,"credential_bytes_exposed":false,"pcm_files":false}));
                std::process::exit(1);
            },
        }
        return;
    }
    if mode == "--fixture-session-recovery" {
        let result=async {
            if words.next().is_some(){return Err(Failure::new("arguments",3));}
            host_only(true)?;
            enrollment::session_recovery_fixture_checks().await
        }.await;
        match result {
            Ok(summary)=>librespot_core::disc_println!("{}",summary),
            Err(error)=>{
                librespot_core::disc_println!("{}",json!({"event":"resident_session_recovery_fixture_summary","success":false,"fixture_only":true,"phase":error.phase,"kind":error.kind,"hardware_actions":0,"credential_bytes_exposed":false,"pcm_files":false}));
                std::process::exit(1);
            }
        }
        return;
    }
    if mode == "--fixture-ended-stop" {
        let result = async {
            if words.next().is_some() { return Err(Failure::new("fixture", 3)); }
            host_only(true)?;
            resident_player::ended_stop_fixture_checks().await
        }.await;
        let (checks, cases) = result.as_ref().copied().unwrap_or((0, 0));
        librespot_core::disc_println!("{}", json!({"event":"resident_ended_stop_fixture_summary",
            "success":result.is_ok(),"fixture_only":true,"checks":checks,"cases":cases,
            "synthetic_native_events":true,"generated_pcm_only":true,
            "production_wait_path_exercised":result.is_ok(),"native_authentication_qualified":false,
            "real_spotify_pcm_qualified":false,"natural_spotify_end_qualified":false,
            "speaker_output":false,"external_network_actions":0,"hardware_actions":0}));
        if let Err(error) = result {
            librespot_core::disc_println!("{}", json!({"event":"resident_ended_stop_fixture_failed",
                "phase":error.phase,"kind":error.kind,"hardware_actions":0}));
            std::process::exit(1);
        }
        return;
    }
    if mode == "--fixture-helper-integration" {
        let mut checks = 0u32;
        let result = (|| {
            host_only(true)?;
            let raw = words.next().ok_or_else(|| Failure::new("arguments", 3))?;
            if words.next().is_some() {
                return Err(Failure::new("arguments", 3));
            }
            let path = std::path::PathBuf::from(raw);
            use std::path::Component;
            let rebuilt: std::path::PathBuf = path.components().collect();
            if !path.is_absolute()
                || rebuilt.as_os_str() != path.as_os_str()
                || path.as_os_str().as_encoded_bytes().contains(&0)
                || path.components().any(|part| {
                    matches!(
                        part,
                        Component::ParentDir | Component::CurDir | Component::Prefix(_)
                    )
                })
            {
                return Err(Failure::new("helper_fixture", 3));
            }
            let mut current = std::path::PathBuf::new();
            for part in path.components() {
                current.push(part);
                let metadata = std::fs::symlink_metadata(&current)
                    .map_err(|_| Failure::new("helper_fixture", 7))?;
                if metadata.file_type().is_symlink() {
                    return Err(Failure::new("helper_fixture", 7));
                }
            }
            checks = native_player::external_helper_fixture_checks(&path)
                .map_err(|_| Failure::new("helper_fixture", 9))?;
            Ok::<(), Failure>(())
        })();
        librespot_core::disc_println!(
            "{}",
            json!({"event":"resident_helper_integration_fixture_summary","success":result.is_ok(),
            "fixture_only":true,"checks":checks,"generated_pcm_only":true,"external_network_actions":0,
            "hardware_actions":0,"alsa_qualified":false,"speaker_output":false})
        );
        if let Err(error) = result {
            librespot_core::disc_println!(
                "{}",
                json!({"event":"resident_helper_integration_fixture_failed","phase":error.phase,"kind":error.kind})
            );
            std::process::exit(1);
        }
        return;
    }
    if matches!(
        mode.as_str(),
        "--resident-service" | "--check-service-config" | "--fixture-service-config"
    ) {
        let fixture = mode == "--fixture-service-config";
        let mut checks = 0;
        let result = async {
            if fixture {
                if words.next().is_some() {
                    return Err(Failure::new("arguments", 3));
                }
                host_only(true)?;
                checks = service_config::fixture_checks()?
                    .checked_add(enrollment::service_policy_fixture_checks()?)
                    .ok_or_else(|| Failure::new("service_config_fixture", 9))?;
                checks = checks
                    .checked_add(
                        controller::persistent_fixture_checks()
                            .map_err(|_| Failure::new("service_config_fixture", 9))?,
                    )
                    .ok_or_else(|| Failure::new("service_config_fixture", 9))?;
                checks = checks
                    .checked_add(
                        pacing::persistent_fixture_checks()
                            .map_err(|_| Failure::new("service_config_fixture", 9))?,
                    )
                    .ok_or_else(|| Failure::new("service_config_fixture", 9))?;
                checks = checks
                    .checked_add(
                        audio_transport::fixture_checks()
                            .map_err(|_| Failure::new("service_config_fixture", 9))?,
                    )
                    .ok_or_else(|| Failure::new("service_config_fixture", 9))?;
                checks = checks
                    .checked_add(
                        native_player::helper_fixture_checks()
                            .map_err(|_| Failure::new("service_config_fixture", 9))?,
                    )
                    .ok_or_else(|| Failure::new("service_config_fixture", 9))?;
            } else {
                let config = service_config::Settings::parse(words)?;
                if mode == "--resident-service" {
                    service_config::create_default_scratch(&config.scratch_dir)?;
                    // Tmpfs pages are not RSS: retire their owning native before
                    // stock/UI processes. Closing CLOEXEC spool fds frees RAM.
                    std::fs::write("/proc/self/oom_score_adj", b"1000")
                        .map_err(|_| Failure::new("scratch", 9))?;
                }
                config.validate()?;
                config.validate_storage()?;
                if !cfg!(target_os = "linux") {
                    return Err(Failure::new("service_config", 9));
                }
                if config.discard_audio {
                    host_only(false)?;
                }
                if mode == "--resident-service" {
                    service_config::install(config)?;
                    service_config::guard()?;
                    enrollment::run(false).await?;
                }
            }
            Ok::<(), Failure>(())
        }
        .await;
        if mode != "--resident-service" {
            librespot_core::disc_println!(
                "{}",
                json!({"event":if fixture{"fixture_service_config_summary"}else{"service_config_summary"},"success":result.is_ok(),"fixture_only":fixture,"checks":checks,"authentication_attempted":false,"storage_mutated":fixture,"socket_created":fixture,"hardware_actions":0})
            );
        }
        if let Err(error) = result {
            librespot_core::disc_println!(
                "{}",
                json!({"event":"resident_service_failed","phase":error.phase,"kind":error.kind})
            );
            std::process::exit(1);
        }
        return;
    }
    if mode == "--fixture-control-actor" && words.next().is_none() {
        let result = async {
            host_only(true)?;
            enrollment::run_interrupt_fixture().await
        }
        .await;
        if let Err(error) = result {
            librespot_core::disc_println!(
                "{}",
                json!({"event":"resident_interrupt_actor_failed","phase":error.phase,"kind":error.kind,"hardware_actions":0})
            );
            std::process::exit(1);
        }
        return;
    }
    if mode == "--fixture-native-adapter" && words.next().is_none() {
        let result = async {
            host_only(true)?;
            let controller =
                controller::fixture_checks().map_err(|_| Failure::new("fixture", 9))?;
            let pacing = pacing::fixture_checks().map_err(|_| Failure::new("fixture", 9))?;
            let sink = native_player::sink_fixtures().map_err(|_| Failure::new("fixture", 9))?;
            let synthetic_adapter = resident_player::synthetic_callback_checks()?;
            let wire = enrollment::playback_wire_fixture_checks().await?;
            let audio_cancel = librespot_audio::cancellation_fixture_checks()
                .map_err(|e| Failure::core("audio_cancel_fixture", e))?;
            let player_cancel = librespot_playback::player::cancellation_fixture_checks()
                .await
                .map_err(|e| Failure::core("player_cancel_fixture", e))?;
            let (adapter, callbacks) = resident_player::fixture_checks().await?;
            Ok::<_, Failure>((
                controller,
                pacing,
                sink,
                synthetic_adapter,
                adapter,
                callbacks,
                wire,
                audio_cancel,
                player_cancel,
            ))
        }
        .await;
        match result {
            Ok((
                controller,
                pacing,
                sink,
                synthetic_adapter,
                adapter,
                callbacks,
                wire,
                audio_cancel,
                player_cancel,
            )) => {
                librespot_core::disc_println!(
                    "{}",
                    json!({"event":"resident_native_adapter_fixture_summary",
                "success":true,"fixture_only":true,"controller_checks":controller,"pacing_checks":pacing,"sink_checks":sink,
                "synthetic_adapter_checks":synthetic_adapter,"synthetic_adapter_events_and_pcm":true,
                "actor_wire_checks":wire,"audio_cancel_checks":audio_cancel,"player_cancel_checks":player_cancel,
                "adapter_checks":adapter,"genuine_native_callbacks":callbacks,"native_loads_enqueued":9,"immediate_load_stop_cases":8,
                "native_load_stopped_while_loading":true,"final_arc_and_loader_joined":true,
                "native_authentication_qualified":false,"real_spotify_pcm_qualified":false,"continuous_playback_qualified":false,
                "resident_ui_integration_qualified":false,"speaker_output":false,"hardware_actions":0})
                )
            }
            Err(error) => {
                librespot_core::disc_println!(
                    "{}",
                    json!({"event":"resident_native_adapter_fixture_failed","phase":error.phase,"kind":error.kind,"hardware_actions":0})
                );
                std::process::exit(1);
            }
        }
        return;
    }
    let valid = matches!(
        mode.as_str(),
        "--qualification-run"
            | "--qualification-persist-initial"
            | "--qualification-resume-audio"
            | "--qualification-catalog-resume"
            | "--qualification-resident-resume"
            | "--fixture-resident"
            | "--qualification-enrollment"
            | "--fixture-enrollment"
            | "--qualification-audio-run"
            | "--qualification-initial-audio-run"
            | "--qualification-metadata-run"
            | "--fixture-metadata"
            | "--fixture-catalog"
            | "--fixture-device-flow"
            | "--fixture-private-export"
            | "--fixture-playback"
            | "--fixture-vault-save"
            | "--fixture-vault-load"
            | "--fixture-vault-faults"
            | "--fixture-vault-erase"
    ) && words.next().is_none();
    let mut metadata_stats = metadata_wire::Stats::default();
    let mut stats = flow::Stats::default();
    let mut flags = Flags::default();
    let mut parser_checks = 0;
    let mut account_flags = account::Flags::default();
    let mut persistence_stats = persistence::Stats::default();
    let playback_state = std::sync::Arc::new(std::sync::Mutex::new(playback::State::default()));
    let persistent = persistence::is_mode(&mode);
    let resident = matches!(
        mode.as_str(),
        "--qualification-resident-resume" | "--fixture-resident"
    );
    let enrollment = matches!(
        mode.as_str(),
        "--qualification-enrollment" | "--fixture-enrollment"
    );
    let result = if valid && enrollment {
        enrollment::run(mode == "--fixture-enrollment").await
    } else if valid && resident {
        service::run(mode == "--fixture-resident").await
    } else if valid && persistent {
        persistence::run(
            &mode,
            &mut persistence_stats,
            &mut stats,
            &mut flags,
            &playback_state,
        )
        .await
    } else if valid {
        run(
            &mode,
            &mut stats,
            &mut flags,
            &mut parser_checks,
            &mut account_flags,
            &playback_state,
            &mut metadata_stats,
        )
        .await
    } else {
        Err(Failure::new("arguments", 3))
    };
    let success = result.is_ok();
    let fixture = mode == "--fixture-device-flow";
    if resident || enrollment {
        // The resident owner emits its own redacted summary after listener/session cleanup.
    } else if persistent {
        librespot_core::disc_println!(
            "{}",
            persistence_stats.summary(&mode, success, &playback_state)
        );
    } else if let Some(vault_mode) = mode.strip_prefix("--fixture-vault-") {
        librespot_core::disc_println!(
            "{}",
            json!({"event":"fixture_vault_summary","mode":vault_mode,"success":success,
            "checks":parser_checks,"fixture_only":true,"synthetic_credentials_only":true,
            "hardware_actions":0,"external_network_actions":0,"key_bytes_exposed":false,
            "credential_bytes_exposed":false,"oauth_tokens_persisted":false})
        );
    } else if fixture {
        librespot_core::disc_println!(
            "{}",
            json!({"event":"fixture_device_flow_summary", "success":success,
            "authorization_accepted":stats.authorization_accepted,"grant_received":stats.grant_received,
            "poll_requests":stats.poll_requests,"slow_downs":stats.slow_downs,"fixture_only":true,
            "interval_scale_millis":100,"scope_echoed":stats.scope_echoed,"private_export_attempted":false,
            "parser_checks":parser_checks,"hardware_actions":0,"external_network_actions":0})
        );
    } else if mode == "--fixture-private-export" {
        librespot_core::disc_println!(
            "{}",
            json!({"event":"fixture_private_export_summary","success":success,"fixture_only":true,
            "hardware_actions":0,"external_network_actions":0})
        );
    } else if mode == "--fixture-catalog" {
        librespot_core::disc_println!(
            "{}",
            json!({"event":"fixture_catalog_summary","success":success,
            "fixture_only":true,"checks":parser_checks,"hardware_actions":0,
            "external_network_actions":0,"private_export_attempted":false,
            "account_content_exposed":false})
        );
    } else if mode == "--fixture-metadata" {
        librespot_core::disc_println!(
            "{}",
            json!({"event":"fixture_metadata_summary", "success":success, "fixture_only":true,
            "checks":parser_checks,"hardware_actions":0,"external_network_actions":0,"private_export_attempted":false})
        );
    } else if mode == "--fixture-playback" {
        librespot_core::disc_println!(
            "{}",
            json!({"event":"fixture_playback_summary","success":success,"fixture_only":true,
            "checks":parser_checks,"hardware_actions":0,"external_network_actions":0,
            "private_export_attempted":false,"pcm_files":false,"speaker_output":false})
        );
    } else {
        let protocol_success = flags.client_token_accepted
            && flags.ap_accepted
            && flags.login5_accepted
            && flags.cache_has_validated_reusable_credentials
            && flags.reconnect_client_token_accepted
            && flags.reconnect_ap_accepted
            && flags.reconnect_login5_accepted
            && flags.reconnect_cache_has_validated_reusable_credentials;
        librespot_core::disc_println!(
            "{}",
            json!({"event":"qualification_protocol_summary","success":protocol_success,
            "device_authorization_received":stats.authorization_accepted,"device_token_received":stats.grant_received,
            "scope_echoed":stats.scope_echoed,"client_token_accepted":flags.client_token_accepted,
            "ap_accepted":flags.ap_accepted,"login5_accepted":flags.login5_accepted,
            "cache_has_validated_reusable_credentials":flags.cache_has_validated_reusable_credentials,
            "reconnect_client_token_accepted":flags.reconnect_client_token_accepted,
            "reconnect_ap_accepted":flags.reconnect_ap_accepted,"reconnect_login5_accepted":flags.reconnect_login5_accepted,
            "reconnect_cache_has_validated_reusable_credentials":flags.reconnect_cache_has_validated_reusable_credentials,
            "same_client_and_device_identity":flags.reconnect_ap_accepted,"tokens_persisted":false,
            "credential_files":false,"credential_protocol_only":true,"account_binding_qualified":false,
            "playback_qualified":false,"hardware_actions":0})
        );
        if mode == "--qualification-metadata-run" {
            librespot_core::disc_println!(
                "{}",
                metadata_stats.summary(success, account_flags.native_username_stable)
            );
        } else {
            let pcm = playback::snapshot(&playback_state);
            librespot_core::disc_println!(
                "{}",
                json!({"event":"qualification_playback_summary","success":success,
            "profile_qualification_skipped":matches!(mode.as_str(),"--qualification-audio-run"|"--qualification-initial-audio-run"),
            "grant_profile_accepted":account_flags.grant_profile_accepted,
            "native_profile_accepted":account_flags.native_profile_accepted,
            "grant_native_account_agreement":account_flags.grant_native_account_agreement,
            "native_username_stable":account_flags.native_username_stable,
            "metadata_accepted":pcm.metadata_accepted,"audio_key_accepted":pcm.audio_key_accepted,
            "track_changed_matched":pcm.track_changed_matched,"playing_matched":pcm.playing_matched,
            "pcm_started":pcm.pcm_started,"pcm_finite":pcm.pcm_finite,
            "pcm_nonzero":pcm.pcm_nonzero_samples>0,"pcm_qualified":pcm.pcm_qualified(),
            "account_binding_qualified":false,"dealer_ready":false,"connect_registered":false,
            "persistence_qualified":false,"pcm_files":false,"speaker_output":false,"hardware_actions":0,
            "pcm_samples":pcm.pcm_samples,"pcm_bytes":pcm.pcm_samples*2,"pcm_nonzero_samples":pcm.pcm_nonzero_samples,
            "pcm_max_samples":playback::MAX_SAMPLES,"sample_rate":playback::SAMPLE_RATE,
            "channels":playback::CHANNELS,"output_limit_seconds":8})
            );
        }
    }
    if let Err(failure) = result {
        librespot_core::disc_println!(
            "{}",
            json!({"event":if fixture {"fixture_device_flow_failed"} else {"qualification_failed"},
            "phase":failure.phase,"kind":failure.kind})
        );
        librespot_core::disc_eprintln!("qualification_failed");
    }
    // A timed-out Player destructor may own a blocked worker. Process exit releases only this probe's
    // memory/sockets/unlinked scratch files; root independently verifies terminal exit and cleanup.
    std::process::exit(if success { 0 } else { 1 });
}

#[cfg(test)]
#[path="resilience_tests.rs"]
mod resilience_tests;
