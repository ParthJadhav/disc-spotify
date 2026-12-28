//! disc-resident-service: the Spotify player service the UI talks to over the catalog socket (`--resident-service`),
//! with a separate host-only qualification feature (native/README.md).
#[cfg(all(
    any(feature = "qualification", feature = "offline-native-catalog-test"),
    any(target_arch = "mips", not(debug_assertions))
))]
compile_error!("synthetic and qualification modes require a debug host build");

mod owned_credentials;
#[cfg(any(test, feature = "qualification"))]
mod qualification;
mod diagnostics;
mod dscp_socket;
mod dscp_wire;
mod helper_timing;
use diagnostics::RecoveryReason;
mod account;
mod audio_transport;
mod catalog;
mod catalog_socket;
#[cfg(any(test, feature = "qualification"))]
mod completion_fixtures;
#[cfg(any(test, feature = "qualification"))]
mod strict_ogg_fixtures;
mod controller;
mod enrollment;
mod entropy_ready;
#[cfg(any(test, feature = "qualification"))]
mod entropy_fixtures;
mod flow;
mod managed_audio;
#[cfg(any(test, feature = "qualification"))]
mod metadata_wire;
mod native_player;
mod pacing;
#[cfg(any(test, feature = "qualification"))]
mod pcm_conversion_fixtures;
#[cfg(any(test, feature = "qualification"))]
mod persistence;
mod playback;
mod protocol;
mod resident_player;
mod response_body;
#[cfg(any(test, feature = "qualification"))]
mod service;
mod service_config;
mod startup;
mod vault;
use librespot_core::{
    authentication::Credentials, cache::Cache, config::SessionConfig,
    session::Session,
};
use serde_json::json;
use std::{future::Future, path::Path, pin::Pin, time::Duration};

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
    fn premium_required() -> Self {
        Self { auth_reason: Some("premium_required"), ..Self::new("access_point", 7) }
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
                    HttpClientError::ResponseTooLarge => {
                        recovery_reason = RecoveryReason::ServerError;
                        transient = true;
                    }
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

async fn login5_auth(session: &Session) -> Result<()> {
    // ProductInfo can invalidate an otherwise accepted AP login while Login5
    // is waiting on HTTP. Wake immediately and keep refusal out of backoff.
    tokio::select! { biased;
        _ = session.invalidated() => {
            return Err(if session.premium_required() {
                Failure::premium_required()
            } else {
                Failure::new("access_point", 14)
            });
        }
        result = session.login5().auth_token() => {
            if session.premium_required() { return Err(Failure::premium_required()); }
            drop(result.map_err(|error| Failure::core("login5", error))?);
        }
    }
    Ok(())
}

async fn authenticate_named(
    session: &Session,
    credentials: Credentials,
    flags: &mut Flags,
    reconnect: bool,
    phase: &'static str,
) -> Result<Credentials> {
    let mut credentials = owned_credentials::OwnedCredentials::new(credentials);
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
    let mut stored = owned_credentials::OwnedCredentials::new(stored);
    if reconnect {
        flags.reconnect_cache_has_validated_reusable_credentials = true;
    } else {
        flags.cache_has_validated_reusable_credentials = true;
    }
    login5_auth(session).await?;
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

mod fp_mode;

fn main() {
    let _=diagnostics::process_uptime_ms();
    fp_mode::check();
    #[cfg(any(test, feature = "qualification"))]
    if qualification::entropy_check() {
        return;
    }
    if let Err(error) = startup::run(async_dispatch) {
        let (phase, kind) = error.diagnostic();
        librespot_core::disc_println!("{}", json!({"event":"resident_startup_failed","status":"STARTUP_REFUSED",
            "phase":phase,"kind":kind,"hardware_actions":0}));
        std::process::exit(1);
    }
}

fn fail_service(error: Failure) -> ! {
    librespot_core::disc_println!(
        "{}",
        json!({"event":"resident_service_failed","phase":error.phase,"kind":error.kind})
    );
    std::process::exit(1);
}

async fn async_dispatch() {
    // Reject malformed argv without panicking or reflecting its contents.
    if std::env::args_os().any(|arg| arg.to_str().is_none()) {
        fail_service(Failure::new("arguments", 3));
    }
    let mut words = std::env::args().skip(1);
    let mode = words.next().unwrap_or_default();
    let run = match mode.as_str() {
        "--resident-service" => true,
        "--check-service-config" => false,
        #[cfg(any(test, feature = "qualification"))]
        _ => return qualification::dispatch(mode, words).await,
        #[cfg(not(any(test, feature = "qualification")))]
        _ => fail_service(Failure::new("arguments", 3)),
    };
    let result = async {
        let config = service_config::Settings::parse(words)?;
        if run {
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
        if run {
            service_config::install(config)?;
            service_config::guard()?;
            enrollment::run_service().await?;
        }
        Ok(())
    }.await;
    if !run {
        librespot_core::disc_println!(
            "{}",
            json!({"event":"service_config_summary","success":result.is_ok(),
                "fixture_only":false,"checks":0,"authentication_attempted":false,
                "storage_mutated":false,"socket_created":false,"hardware_actions":0})
        );
    }
    if let Err(error) = result {
        fail_service(error);
    }
}

#[cfg(test)]
#[path="resilience_tests.rs"]
mod resilience_tests;

#[cfg(all(test, feature = "offline-native-catalog-test"))]
mod refresh_fixtures;
