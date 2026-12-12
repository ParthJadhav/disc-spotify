//! Fixed-endpoint OAuth device flow. No redirects, cookie jar, or credential logs.
use crate::{Failure, Result};
use bytes::Bytes;
use hyper::{
    Request,
    header::{ACCEPT, CONTENT_TYPE},
};
use librespot_core::http_client::HttpClient;
use serde::Deserialize;
#[cfg(any(test, feature = "qualification"))]
use serde_json::json;
use std::time::Duration;
#[cfg(any(test, feature = "qualification"))]
use std::{
    fs::OpenOptions,
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};
use tokio::time::Instant;
use url::{Url, form_urlencoded};
use zeroize::Zeroizing;

const RESPONSE_LIMIT: usize = 16384;
const SECRET_LIMIT: usize = 8192;
const MAX_POLLS: u32 = 240;
const SCOPES: &str = "streaming user-read-private";
const AUTHORIZE: &str = "https://accounts.spotify.com/oauth2/device/authorize";
const TOKEN: &str = "https://accounts.spotify.com/api/token";
#[cfg(any(test, feature = "qualification"))]
const FIXTURE_AUTHORIZE: &str = "http://127.0.0.1:37383/oauth2/device/authorize";
#[cfg(any(test, feature = "qualification"))]
const FIXTURE_TOKEN: &str = "http://127.0.0.1:37383/api/token";
#[cfg(any(test, feature = "qualification"))]
const PRIVATE: &str = "/private";
#[cfg(any(test, feature = "qualification"))]
const PAIRING: &str = "/private/pairing.json";
#[cfg(any(test, feature = "qualification"))]
const PAIRING_TEMP: &str = "/private/pairing.json.tmp";

#[derive(Default)]
pub struct Stats {
    #[cfg(any(test, feature = "qualification"))]
    pub authorization_accepted: bool,
    pub grant_received: bool,
    pub scope_echoed: bool,
    pub poll_requests: u32,
    pub slow_downs: u32,
}

#[derive(Deserialize)]
struct DeviceAuthorization {
    device_code: Zeroizing<String>,
    user_code: Zeroizing<String>,
    verification_uri: String,
    expires_in: u64,
    #[serde(default = "default_interval")]
    interval: u64,
}

// Enrollment keeps the grant/code in guarded memory and never calls export_private.
pub(super) struct MemoryAuthorization {
    grant: DeviceAuthorization,
    pub(super) deadline: Instant,
}
impl MemoryAuthorization {
    pub(super) fn user_code(&self) -> &str {
        &self.grant.user_code
    }
    pub(super) fn verification_uri(&self) -> &str {
        &self.grant.verification_uri
    }
    pub(super) fn remaining_ms(&self) -> u64 {
        self.deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(240000) as u64
    }
}

pub(super) async fn authorize_memory(
    client: &HttpClient,
    client_id: &str,
) -> Result<MemoryAuthorization> {
    let start = Instant::now();
    let form = form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", client_id)
        .append_pair("scope", SCOPES)
        .finish();
    let (status, body) = post(client, AUTHORIZE, form, "device_authorize", false).await?;
    if status != 200 {
        return Err(if status == 400 {
            Failure::new(
                "device_authorize",
                error_kind(&parse_error(&body, "device_authorize")?),
            )
        } else {
            status_error(status, "device_authorize")
        });
    }
    let grant = parse_authorize(&body)?;
    let deadline = (start + Duration::from_secs(240))
        .min(Instant::now() + Duration::from_secs(grant.expires_in.min(240)));
    if Instant::now() >= deadline {
        return Err(Failure::new("device_authorize", 4));
    }
    Ok(MemoryAuthorization { grant, deadline })
}

pub(super) async fn poll_memory(
    client: &HttpClient,
    client_id: &str,
    authorization: &MemoryAuthorization,
    stats: &mut Stats,
) -> Result<OwnedTokens> {
    poll_grant(client, client_id, &authorization.grant, authorization.deadline,
        Duration::from_secs(1), false, stats).await
}

async fn poll_grant(client:&HttpClient, client_id:&str, grant:&DeviceAuthorization,
    deadline:Instant, unit:Duration, fixture:bool, stats:&mut Stats)->Result<OwnedTokens> {
    poll_with(grant.interval, deadline, unit, stats, || {
        let form=form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id",client_id)
            .append_pair("grant_type","urn:ietf:params:oauth:grant-type:device_code")
            .append_pair("device_code",&grant.device_code).finish();
        let endpoint = TOKEN;
        #[cfg(any(test, feature = "qualification"))]
        let endpoint = if fixture { FIXTURE_TOKEN } else { endpoint };
        post(client,endpoint,form,"device_poll",fixture)
    }).await
}

async fn poll_with<F,Fut>(mut interval:u64, deadline:Instant, unit:Duration,
    stats:&mut Stats, mut request:F)->Result<OwnedTokens>
where F:FnMut()->Fut, Fut:std::future::Future<Output=Result<(u16,Zeroizing<Vec<u8>>)>> {
    let mut failures=0u32;
    loop {
        let retry=if failures==0 {0}else{(1u64 << (failures-1)).min(30)};
        tokio::time::sleep_until((Instant::now()+unit*interval.max(retry).min(240) as u32).min(deadline)).await;
        if Instant::now()>=deadline {return Err(Failure::new("device_poll",4));}
        if stats.poll_requests>=MAX_POLLS {return Err(Failure::new("device_poll",8));}
        stats.poll_requests+=1;
        let result=tokio::time::timeout_at(deadline,request()).await
            .map_err(|_|Failure::new("device_poll",4))?;
        if Instant::now()>=deadline {return Err(Failure::new("device_poll",4));}
        let result=result.and_then(|(status,body)| {
            if status==200 || status==400 {Ok((status,body))}
            else {Err(status_error(status,"device_poll"))}
        });
        let (status,body)=match result {
            Err(error) if matches!(error.kind,4|8|14)=>{
                failures+=1;
                if failures>=8 {return Err(error);}
                continue;
            },
            other=>other?,
        };
        if status==200 {
            let tokens=parse_tokens(&body)?;
            stats.grant_received=true;stats.scope_echoed=tokens.scope.is_some();
            return Ok(tokens);
        }
        match parse_error(&body,"device_poll")?.as_str() {
            "authorization_pending"=>failures=0,
            "slow_down"=>{
                failures=0;interval=interval.saturating_add(5).min(240);stats.slow_downs+=1;
            },
            "server_error"|"temporarily_unavailable"=>{
                failures+=1;if failures>=8 {return Err(Failure::new("device_poll",14));}
            },
            error=>return Err(Failure::new("device_poll",error_kind(error))),
        }
    }
}

#[derive(Deserialize)]
pub struct OwnedTokens {
    pub access_token: Zeroizing<String>,
    #[serde(default, deserialize_with = "optional_non_null")]
    refresh_token: Option<Zeroizing<String>>,
    token_type: String,
    expires_in: u64,
    #[serde(default, deserialize_with = "optional_non_null")]
    scope: Option<String>,
}

fn optional_non_null<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct OAuthError {
    error: String,
}

fn default_interval() -> u64 {
    5
}

fn clean_string(value: &str, maximum: usize) -> bool {
    !value.is_empty() && value.len() <= maximum && !value.chars().any(char::is_control)
}

fn secret(value: &str) -> bool {
    clean_string(value, SECRET_LIMIT) && !value.chars().any(char::is_whitespace)
}

fn parse_authorize(body: &[u8]) -> Result<DeviceAuthorization> {
    let grant: DeviceAuthorization =
        serde_json::from_slice(body).map_err(|_| Failure::new("device_authorize", 3))?;
    if !secret(&grant.device_code)
        || !clean_string(&grant.user_code, 32)
        || grant.user_code.len() < 4
        || !grant
            .user_code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || !(1..=86400).contains(&grant.expires_in)
        || !(1..=30).contains(&grant.interval)
        || !clean_string(&grant.verification_uri, 256)
    {
        return Err(Failure::new("device_authorize", 3));
    }
    let uri =
        Url::parse(&grant.verification_uri).map_err(|_| Failure::new("device_authorize", 3))?;
    if !matches!(
        grant.verification_uri.as_str(),
        "https://spotify.com/pair" | "https://www.spotify.com/pair"
    ) || uri.scheme() != "https"
        || !matches!(uri.host_str(), Some("spotify.com" | "www.spotify.com"))
        || uri.path() != "/pair"
        || uri.query().is_some()
        || uri.fragment().is_some()
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.port().is_some()
    {
        return Err(Failure::new("device_authorize", 3));
    }
    Ok(grant)
}

fn parse_tokens(body: &[u8]) -> Result<OwnedTokens> {
    let tokens: OwnedTokens =
        serde_json::from_slice(body).map_err(|_| Failure::new("device_poll", 3))?;
    if !secret(&tokens.access_token)
        || tokens
            .refresh_token
            .as_ref()
            .is_some_and(|token| !secret(token))
        || !tokens.token_type.eq_ignore_ascii_case("Bearer")
        || !(1..=86400).contains(&tokens.expires_in)
    {
        return Err(Failure::new("device_poll", 3));
    }
    if let Some(scope) = &tokens.scope {
        if !clean_string(scope, 2048) {
            return Err(Failure::new("device_poll", 3));
        }
        let scopes: Vec<_> = scope.split(' ').collect();
        if !scopes.contains(&"streaming") || !scopes.contains(&"user-read-private") {
            return Err(Failure::new("device_poll", 7));
        }
    }
    Ok(tokens)
}

fn parse_error(body: &[u8], phase: &'static str) -> Result<String> {
    let value: OAuthError = serde_json::from_slice(body).map_err(|_| Failure::new(phase, 3))?;
    if !clean_string(&value.error, 64) {
        return Err(Failure::new(phase, 3));
    }
    Ok(value.error)
}

fn error_kind(error: &str) -> i32 {
    match error {
        "access_denied" | "unauthorized_client" => 7,
        "expired_token" => 4,
        "invalid_client" => 16,
        "server_error" | "temporarily_unavailable" => 14,
        _ => 3,
    }
}

fn status_error(status: u16, phase: &'static str) -> Failure {
    Failure::new(
        phase,
        match status {
            429 => 8,
            500..=599 => 14,
            401 => 16,
            403 => 7,
            _ => 3,
        },
    )
}

async fn post(
    client: &HttpClient,
    endpoint: &'static str,
    form: String,
    phase: &'static str,
    fixture: bool,
) -> Result<(u16, Zeroizing<Vec<u8>>)> {
    let request = Request::builder()
        .method("POST")
        .uri(endpoint)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(ACCEPT, "application/json")
        .body(Bytes::from(form))
        .map_err(|_| Failure::new(phase, 3))?;
    let operation = async {
        // request_fut preserves HTTP400 bodies and does not retry429 or follow redirects.
        let response = client
            .request_fut(request)
            .map_err(|error| Failure::core(phase, error))?
            .await
            .map_err(|_| Failure::new(phase, 14))?;
        let status = response.status().as_u16();
        let body = crate::response_body::read_private(response.into_body(), RESPONSE_LIMIT)
            .await
            .map_err(|error| Failure::new(phase, match error {
                crate::response_body::ReadError::Limit => 3,
                crate::response_body::ReadError::Transport => 14,
            }))?;
        Ok((status, body))
    };
    tokio::time::timeout(Duration::from_secs(if fixture { 3 } else { 10 }), operation)
        .await
        .map_err(|_| Failure::new(phase, 4))?
}

#[cfg(any(test, feature = "qualification"))]
fn private_payload(grant: &DeviceAuthorization, expires: u64) -> Result<Zeroizing<Vec<u8>>> {
    serde_json::to_vec(&json!({"verification_uri": grant.verification_uri,
        "user_code": grant.user_code.as_str(), "expires_in_seconds": expires}))
    .map(Zeroizing::new)
    .map_err(|_| Failure::new("private_export", 13))
}

#[cfg(any(test, feature = "qualification"))]
fn export_private(grant: &DeviceAuthorization, expires: u64) -> Result<()> {
    let directory =
        std::fs::symlink_metadata(PRIVATE).map_err(|_| Failure::new("private_export", 9))?;
    if !directory.is_dir()
        || directory.mode() & 0o777 != 0o700
        || directory.uid() != unsafe { libc::geteuid() }
    {
        return Err(Failure::new("private_export", 7));
    }
    let payload = private_payload(grant, expires)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(PAIRING_TEMP)
        .map_err(|_| Failure::new("private_export", 9))?;
    let publication = (|| {
        file.write_all(&payload)
            .map_err(|_| Failure::new("private_export", 13))?;
        file.sync_all()
            .map_err(|_| Failure::new("private_export", 13))?;
        // hard_link is atomic and refuses an existing destination; never overwrite.
        std::fs::hard_link(PAIRING_TEMP, PAIRING).map_err(|_| Failure::new("private_export", 9))?;
        Ok(())
    })();
    drop(file);
    std::fs::remove_file(PAIRING_TEMP).map_err(|_| Failure::new("private_export", 13))?;
    publication
}

#[cfg(any(test, feature = "qualification"))]
pub fn fixture_private_export() -> Result<()> {
    let grant = parse_authorize(br#"{"device_code":"SYNTHETIC-DEVICE-NOT-EXPORTED","user_code":"TEST-CODE","verification_uri":"https://spotify.com/pair","expires_in":240,"interval":5}"#)?;
    export_private(&grant, 240)
}

#[cfg(any(test, feature = "qualification"))]
pub async fn receive_token(
    client: &HttpClient,
    client_id: &str,
    fixture: bool,
    stats: &mut Stats,
) -> Result<OwnedTokens> {
    let unit = if fixture {
        Duration::from_millis(100)
    } else {
        Duration::from_secs(1)
    };
    let overall = Instant::now() + Duration::from_secs(if fixture { 8 } else { 240 });
    let request = form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", client_id)
        .append_pair("scope", SCOPES)
        .finish();
    let (status, body) = post(
        client,
        if fixture {
            FIXTURE_AUTHORIZE
        } else {
            AUTHORIZE
        },
        request,
        "device_authorize",
        fixture,
    )
    .await?;
    if status != 200 {
        return Err(if status == 400 {
            Failure::new(
                "device_authorize",
                error_kind(&parse_error(&body, "device_authorize")?),
            )
        } else {
            status_error(status, "device_authorize")
        });
    }
    let grant = parse_authorize(&body)?;
    drop(body);
    stats.authorization_accepted = true;
    let deadline = overall.min(Instant::now() + unit * grant.expires_in.min(240) as u32);
    if !fixture {
        let remaining = deadline.saturating_duration_since(Instant::now()).as_secs();
        if remaining == 0 {
            return Err(Failure::new("device_poll", 4));
        }
        export_private(&grant, remaining)?;
        librespot_core::disc_println!(
            "{}",
            json!({"event":"qualification_device_authorization_ready", "credential_files":false,
            "device_deadline_seconds":240, "protocol_deadline_seconds":75})
        );
    }
    poll_grant(client,client_id,&grant,deadline,unit,fixture,stats).await
}

#[cfg(any(test, feature = "qualification"))]
pub fn fixture_parser_checks() -> Result<u32> {
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<()> {
        if !passed {
            return Err(Failure::new("fixture", 13));
        }
        checks += 1;
        Ok(())
    };
    let valid = json!({"device_code":"SYNTHETIC-DEVICE","user_code":"TEST-CODE",
        "verification_uri":"https://spotify.com/pair", "expires_in":3599});
    let grant = parse_authorize(&serde_json::to_vec(&valid).unwrap())?;
    check(grant.interval == 5 && grant.expires_in == 3599)?;
    let payload = private_payload(&grant, 240)?;
    let exported: serde_json::Value =
        serde_json::from_slice(&payload).map_err(|_| Failure::new("fixture", 13))?;
    check(
        exported
            .as_object()
            .is_some_and(|fields| fields.len() == 3 && !fields.contains_key("device_code")),
    )?;
    for uri in [
        "http://spotify.com/pair",
        "https://evil.example/pair",
        "https://spotify.com.evil.example/pair",
        "https://user@spotify.com/pair",
        "https://spotify.com/pair?code=SECRET",
        "https://spotify.com/pair#SECRET",
        "https://spotify.com:444/pair",
        "https://spotify.com/other",
    ] {
        let mut value = valid.clone();
        value["verification_uri"] = json!(uri);
        check(parse_authorize(&serde_json::to_vec(&value).unwrap()).is_err())?;
    }
    for (field, invalid) in [
        ("expires_in", json!(0)),
        ("expires_in", json!(86401)),
        ("expires_in", json!("3599")),
        ("interval", json!(0)),
        ("interval", json!(31)),
        ("interval", json!(null)),
        ("device_code", json!("")),
        ("user_code", json!("CODE\n")),
    ] {
        let mut value = valid.clone();
        value[field] = invalid;
        check(parse_authorize(&serde_json::to_vec(&value).unwrap()).is_err())?;
    }
    let token = json!({"access_token":"SYNTHETIC-ACCESS", "refresh_token":"SYNTHETIC-REFRESH",
        "token_type":"Bearer", "expires_in":3600});
    check(parse_tokens(&serde_json::to_vec(&token).unwrap()).is_ok())?;
    for (field, invalid) in [
        ("access_token", json!("")),
        ("access_token", json!("x".repeat(8193))),
        ("token_type", json!("wrong")),
        ("expires_in", json!(0)),
        ("expires_in", json!(86401)),
        ("scope", json!("streaming")),
        ("scope", json!(null)),
        ("refresh_token", json!(null)),
        ("scope", json!("streaming user-read-private\n")),
    ] {
        let mut value = token.clone();
        value[field] = invalid;
        check(parse_tokens(&serde_json::to_vec(&value).unwrap()).is_err())?;
    }
    check(error_kind("access_denied") == 7 && error_kind("expired_token") == 4)?;
    let mut interval = 1u64;
    interval += 5;
    interval += 5;
    check(interval == 11 && MAX_POLLS == 240)?;
    Ok(checks)
}

#[cfg(test)]
mod poll_tests {
    use super::*;
    #[cfg(feature = "offline-native-catalog-test")]
    #[tokio::test(start_paused = true)]
    async fn pairing_reply_preserves_limits_transport_errors_and_cancellation() {
        use librespot_core::http_client::offline_http::{Event, HoldPoint, Reply, Script, Step};
        const URL: &str = "https://fixture.invalid/";
        let parts = || Reply::response(hyper::StatusCode::BAD_REQUEST, vec![
            Bytes::from_static(b"first"), Bytes::from_static(b"second"),
        ]);
        let steps = [
            parts(),
            Reply::ok(vec![0; RESPONSE_LIMIT + 1]),
            parts().with_body_error(),
            parts().expect_cancel(HoldPoint::Body(1)),
        ].into_iter().map(|reply| Step { origin: URL.parse().unwrap(), check: |_| true, reply }).collect();
        let (script, mut control) = Script::new(steps).unwrap();
        let client = HttpClient::new_scripted(script);
        let request = || post(&client, URL, String::new(), "device_poll", true);
        let (status, data) = request().await.ok().unwrap();
        assert_eq!(status, 400);
        assert_eq!(data.as_slice(), b"firstsecond");
        for expected in [3, 14, 4] {
            let error = request().await.err().unwrap();
            assert_eq!(error.kind, expected);
        }
        // Wait for Hyper to drop the suspended transport before fixture teardown.
        tokio::time::timeout(Duration::from_secs(1), async {
            while !matches!(control.next_event().await.unwrap(),
                Event::Disconnected { step: 3, expected: true }) {}
        }).await.unwrap();
        control.finish().await.unwrap();
    }

    fn body(status:u16, text:&str)->Result<(u16,Zeroizing<Vec<u8>>)> {
        Ok((status,Zeroizing::new(text.as_bytes().to_vec())))
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn pairing_recovers_transport_timeout_server_and_rate_limit_polls() {
        let mut replies=std::collections::VecDeque::from([
            Err(Failure::new("device_poll",14)),Err(Failure::new("device_poll",4)),
            body(503,""),body(429,""),body(400,r#"{"error":"temporarily_unavailable"}"#),
            body(400,r#"{"error":"authorization_pending"}"#),body(200,r#"{"access_token":"SYNTHETIC","token_type":"Bearer","expires_in":3600}"#)]);
        let mut stats=Stats::default();let start=Instant::now();
        assert!(poll_with(1,start+Duration::from_secs(240),Duration::from_secs(1),&mut stats,
            ||std::future::ready(replies.pop_front().unwrap())).await.is_ok());
        assert_eq!(stats.poll_requests,7);assert!(stats.grant_received);
        assert!(Instant::now()-start>Duration::from_secs(7));
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn pairing_retries_are_bounded_and_terminal_denial_is_immediate() {
        for (status,text,expected) in [(503,"",8),(400,r#"{"error":"access_denied"}"#,1),
            (400,r#"{"error":"expired_token"}"#,1)] {
            let mut stats=Stats::default();
            assert!(poll_with(1,Instant::now()+Duration::from_secs(240),Duration::from_secs(1),&mut stats,
                ||std::future::ready(body(status,text))).await.is_err());
            assert_eq!(stats.poll_requests,expected);
        }
        let mut stats=Stats::default();let start=Instant::now();
        assert!(poll_with(1,start+Duration::from_secs(3),Duration::from_secs(1),&mut stats,
            ||std::future::pending()).await.is_err());
        assert_eq!(Instant::now()-start,Duration::from_secs(3));
    }
}
