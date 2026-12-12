//! Service-boundary classifications use generated errors and in-memory HTTP only.
use super::*;
use librespot_core::{error::ErrorKind, http_client::{HttpClient, HttpClientError}};
#[cfg(feature="offline-native-catalog-test")]
use librespot_core::http_client::offline_http::{Reply,Script,Step};
use std::io;

fn retry(error:librespot_core::Error) {
    let failure=Failure::core("access_point",error);
    assert!(failure.saved_auth_retry,"kind {} was not retryable",failure.kind);
    assert!(!Failure::core("vault",librespot_core::Error::unavailable("fixture")).saved_auth_retry);
}
#[test]
fn transient_dns() {retry(io::Error::new(io::ErrorKind::NotConnected,io::Error::new(io::ErrorKind::NotFound,"synthetic DNS")).into());}
#[test]
fn transient_network_unreachable() {retry(io::Error::from_raw_os_error(libc::ENETUNREACH).into());}
#[test]
fn transient_connection_reset() {retry(io::Error::from_raw_os_error(libc::ECONNRESET).into());}
#[test]
fn transient_eof() {retry(io::Error::from(io::ErrorKind::UnexpectedEof).into());}
#[test]
fn transient_timeout() {retry(io::Error::from(io::ErrorKind::TimedOut).into());}
#[test]
fn oversized_response_does_not_refuse_the_saved_grant() {
    for phase in ["login5", "client_token", "access_point"] {
        let failure = Failure::core(phase, HttpClientError::ResponseTooLarge.into());
        assert!(failure.saved_auth_retry);
        assert_eq!(failure.auth_reason, None);
        assert_eq!(failure.recovery_reason, RecoveryReason::ServerError);
    }
}
#[test]
fn transient_http_429() {
    retry(HttpClientError::StatusCode(hyper::StatusCode::TOO_MANY_REQUESTS).into());
    let failure=Failure::core("login5",HttpClientError::RateLimited{retry_after:Duration::from_secs(10)}.into());
    assert!(failure.saved_auth_retry);assert_eq!(failure.retry_after,Duration::from_secs(10));
}
#[test]
fn transient_http_5xx_including_502() {
    for code in 500..=599 {retry(HttpClientError::StatusCode(hyper::StatusCode::from_u16(code).unwrap()).into());}
}
#[cfg(feature="offline-native-catalog-test")]
#[tokio::test]
async fn transient_incomplete_response() {
    let (script,mut control)=Script::new(vec![Step{origin:"https://fixture.invalid/".parse().unwrap(),check:|_|true,reply:Reply::disconnect()}]).unwrap();
    let client=HttpClient::new_scripted(script);
    let error=client.request(hyper::Request::builder().uri("https://fixture.invalid/").body(bytes::Bytes::new()).unwrap()).await.err().unwrap();
    retry(error);
    control.finish().await.unwrap();
}
#[test]
fn authentication_refusal_reasons_are_distinct_and_never_retry() {
    use librespot_protocol::keyexchange::ErrorCode;
    for (code,expected) in [(ErrorCode::BadCredentials,"credentials_refused"),(ErrorCode::PremiumAccountRequired,"premium_required"),(ErrorCode::ApplicationBanned,"client_banned")] {
        let failure=Failure::core("access_point",librespot_core::ApAuthenticationError::LoginFailed(code).into());
        assert_eq!(failure.auth_reason,Some(expected));assert!(!failure.saved_auth_retry);
    }
    for (code,expected) in [(401,"credentials_refused"),(403,"credentials_refused"),(402,"premium_required"),(451,"authentication_failed")] {
        let failure=Failure::core("login5",HttpClientError::StatusCode(hyper::StatusCode::from_u16(code).unwrap()).into());
        assert_eq!(failure.auth_reason,Some(expected));assert!(!failure.saved_auth_retry);
    }
    for kind in [ErrorKind::FailedPrecondition,ErrorKind::DataLoss,ErrorKind::PermissionDenied] {
        assert!(!Failure::core("login5",librespot_core::Error::new(kind,"synthetic permanent failure")).saved_auth_retry);
    }
}
#[cfg(feature="offline-native-catalog-test")]
#[tokio::test(start_paused=true)]
async fn http_retry_after_is_capped_and_retries_are_finite() {
    let steps=(0..3).map(|_| {
        let mut reply=Reply::response(hyper::StatusCode::TOO_MANY_REQUESTS,vec![]);
        reply.headers.insert("Retry-After","10".parse().unwrap());
        Step{origin:"https://fixture.invalid/".parse().unwrap(),check:|_|true,reply}
    }).collect();
    let (script,mut control)=Script::new(steps).unwrap();let client=HttpClient::new_scripted(script);
    let start=tokio::time::Instant::now();
    let error=client.request(hyper::Request::builder().uri("https://fixture.invalid/").body(bytes::Bytes::new()).unwrap()).await.err().unwrap();
    assert_eq!(start.elapsed(),Duration::from_secs(20));
    let failure=Failure::core("login5",error);assert!(failure.saved_auth_retry);assert_eq!(failure.retry_after,Duration::from_secs(10));
    control.finish().await.unwrap();
}

#[cfg(feature = "offline-native-catalog-test")]
#[tokio::test(start_paused = true)]
async fn short_http_retries_spread_after_the_provider_minimum() {
    const URL: &str = "https://fixture.invalid/";
    for seconds in [None, Some(0), Some(1), Some(3), Some(9)] {
        let mut limited = Reply::response(hyper::StatusCode::TOO_MANY_REQUESTS, vec![]);
        if let Some(value) = seconds {
            limited.headers.insert("Retry-After", value.to_string().parse().unwrap());
        }
        let steps = [limited, Reply::ok(bytes::Bytes::new())].into_iter()
            .map(|reply| Step { origin: URL.parse().unwrap(), check: |_| true, reply })
            .collect();
        let (script, mut control) = Script::new(steps).unwrap();
        let client = HttpClient::new_scripted(script);
        let request = hyper::Request::builder().uri(URL).body(bytes::Bytes::new()).unwrap();
        let started = tokio::time::Instant::now();
        client.request(request).await.unwrap();
        let minimum = Duration::from_secs(seconds.unwrap_or(1).max(1));
        assert!(started.elapsed() > minimum);
        assert!(started.elapsed() <= minimum + Duration::from_secs(1));
        control.finish().await.unwrap();
    }
}

#[cfg(feature = "offline-native-catalog-test")]
#[tokio::test(start_paused = true)]
async fn http_long_throttle_is_immediate_and_shared_only_with_the_same_host() {
    const FIRST: &str = "https://fixture.invalid/";
    const OTHER: &str = "https://other.invalid/";
    let mut limited = Reply::response(hyper::StatusCode::TOO_MANY_REQUESTS, vec![]);
    limited.headers.insert("Retry-After", "99999999999999".parse().unwrap());
    let steps = [(FIRST, limited), (OTHER, Reply::ok(bytes::Bytes::new())),
                 (FIRST, Reply::ok(bytes::Bytes::new()))]
        .into_iter()
        .map(|(url, reply)| Step { origin: url.parse().unwrap(), check: |_| true, reply })
        .collect();
    let (script, mut control) = Script::new(steps).unwrap();
    let client = HttpClient::new_scripted(script);
    let request = |url: &str| hyper::Request::builder().uri(url).body(bytes::Bytes::new()).unwrap();
    let started = tokio::time::Instant::now();
    let failure = Failure::core("login5", client.request(request(FIRST)).await.err().unwrap());
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert!(failure.saved_auth_retry);
    assert_eq!(failure.recovery_reason, RecoveryReason::RateLimited);
    assert_eq!(failure.retry_after, Duration::from_secs(30));
    assert!(client.request(request(OTHER)).await.is_ok());
    tokio::time::advance(Duration::from_secs(29)).await;
    // Catalog and playback also send single-shot requests to this host.
    let refused = client.request_fut(request(FIRST)).err().expect("raw dispatch bypassed cooldown");
    let refused = Failure::core("catalog_metadata", refused);
    assert_eq!(refused.recovery_reason, RecoveryReason::RateLimited);
    assert_eq!(refused.retry_after, Duration::from_secs(1));
    assert!(!refused.saved_auth_retry);
    let failure = Failure::core("login5", client.request(request(FIRST)).await.err().unwrap());
    assert_eq!(failure.retry_after, Duration::from_secs(1));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(client.request(request(FIRST)).await.is_ok());
    control.finish().await.unwrap();
}

#[cfg(feature = "offline-native-catalog-test")]
#[tokio::test(start_paused = true)]
async fn http_throttle_survives_cancelled_wait_and_does_not_spin_on_stale_hints() {
    const URL: &str = "https://fixture.invalid/";
    let steps = ["-1", "0", "Sun, 06 Nov 1994 08:49:37 GMT"].into_iter().map(|value| {
        let mut reply = Reply::response(hyper::StatusCode::TOO_MANY_REQUESTS, vec![]);
        reply.headers.insert("Retry-After", value.parse().unwrap());
        Step { origin: URL.parse().unwrap(), check: |_| true, reply }
    }).collect();
    let (script, mut control) = Script::new(steps).unwrap();
    let client = HttpClient::new_scripted(script);
    let request = || hyper::Request::builder().uri(URL).body(bytes::Bytes::new()).unwrap();
    for _ in 0..3 {
        assert!(tokio::time::timeout(Duration::from_millis(100), client.request(request())).await.is_err());
        let failure = Failure::core("login5", client.request(request()).await.err().unwrap());
        assert!(failure.retry_after > Duration::from_millis(800));
        tokio::time::advance(Duration::from_secs(1)).await;
    }
    control.finish().await.unwrap();
}

#[cfg(feature = "offline-native-catalog-test")]
#[tokio::test(start_paused = true)]
async fn http_throttle_keeps_longest_eight_host_deadlines() {
    let origin = |n| format!("https://host-{n}.invalid/");
    let mut steps: Vec<_> = (0..9).map(|n| {
        let mut reply = Reply::response(hyper::StatusCode::TOO_MANY_REQUESTS, vec![]);
        reply.headers.insert("Retry-After", (11 + n).to_string().parse().unwrap());
        Step { origin: origin(n).parse().unwrap(), check: |_| true, reply }
    }).collect();
    steps.push(Step { origin: origin(0).parse().unwrap(), check: |_| true, reply: Reply::ok(bytes::Bytes::new()) });
    let (script, mut control) = Script::new(steps).unwrap();
    let client = HttpClient::new_scripted(script);
    let request = |n| hyper::Request::builder().uri(origin(n)).body(bytes::Bytes::new()).unwrap();
    for n in 0..9 {
        let error = client.request(request(n)).await.err().unwrap();
        assert_eq!(Failure::core("login5", error).retry_after, Duration::from_secs(11 + n));
    }
    for n in 1..9 {
        let error = client.request_fut(request(n)).err().expect("missing cooldown");
        assert_eq!(Failure::core("login5", error).retry_after, Duration::from_secs(11 + n));
    }
    assert!(client.request(request(0)).await.is_ok());
    control.finish().await.unwrap();
}

#[test]
fn http_bad_cdn_hint_does_not_hide_the_provider_delay() {
    let mut headers = hyper::HeaderMap::new();
    headers.insert("X-RateLimit-Next", "invalid".parse().unwrap());
    headers.insert("Fastly-RateLimit-Reset", "0".parse().unwrap());
    headers.insert("Retry-After", "7".parse().unwrap());
    assert_eq!(HttpClient::get_retry_after(&headers), Some(Duration::from_secs(7)));
}

#[cfg(feature="offline-native-catalog-test")]
#[tokio::test(start_paused=true)]
async fn login5_protocol_transient_failures_retry_at_the_service_boundary() {
    use librespot_protocol::{clienttoken_http::{ClientTokenResponse,ClientTokenResponseType},login5::{LoginResponse,LoginError,login_response::Response}};
    use protobuf::Message;
    for code in [LoginError::TIMEOUT,LoginError::TOO_MANY_ATTEMPTS,LoginError::TRY_AGAIN_LATER,LoginError::INVALID_CREDENTIALS] {
        let mut client=ClientTokenResponse::new();client.response_type=ClientTokenResponseType::RESPONSE_GRANTED_TOKEN_RESPONSE.into();
        let granted=client.mut_granted_token();granted.token="SYNTHETIC-CLIENT".into();granted.expires_after_seconds=3600;granted.refresh_after_seconds=3600;
        let mut response=LoginResponse::new();response.response=Some(Response::Error(code.into()));
        let mut steps=vec![Step{origin:"https://clienttoken.spotify.com/".parse().unwrap(),check:|_|true,reply:Reply::ok(client.write_to_bytes().unwrap())}];
        let attempts=if code==LoginError::INVALID_CREDENTIALS{1}else{3};
        steps.extend((0..attempts).map(|_|Step{origin:"https://login5.spotify.com/".parse().unwrap(),check:|_|true,reply:Reply::ok(response.write_to_bytes().unwrap())}));
        let (script,mut control)=Script::new(steps).unwrap();
        let session=Session::new_offline_http(SessionConfig::default(),script).unwrap();
        session.set_username("SYNTHETIC");session.set_auth_data(b"SYNTHETIC-STORED");
        let started = tokio::time::Instant::now();
        let failure=Failure::core("login5",session.login5().auth_token().await.err().unwrap());
        if code == LoginError::INVALID_CREDENTIALS {
            assert_eq!(started.elapsed(), Duration::ZERO);
        } else {
            assert!(started.elapsed() > Duration::from_secs(9));
            assert!(started.elapsed() <= Duration::from_secs(10));
        }
        assert_eq!(failure.saved_auth_retry,code!=LoginError::INVALID_CREDENTIALS,"{code:?}: kind {}",failure.kind);
        session.shutdown();control.finish().await.unwrap();
    }
}
#[test]
fn retry_after_numeric_limits_and_http_date() {
    let mut headers=hyper::HeaderMap::new();
    for (value,expected) in [("999999999999999",10),("999999999999999999999999999",10),("-1",0),("Sun, 06 Nov 1994 08:49:37 GMT",0)] {
        headers.insert("Retry-After",value.parse().unwrap());
        assert_eq!(HttpClient::get_retry_after(&headers),Some(Duration::from_secs(expected)));
    }
}

#[test]
fn diagnostic_classification_keeps_real_failure_evidence() {
    for (error,reason) in [
        (librespot_core::Error::from(io::Error::new(io::ErrorKind::NotConnected,"failed to lookup address: synthetic resolver")),RecoveryReason::Dns),
        (librespot_core::Error::from(io::Error::from_raw_os_error(libc::ENETUNREACH)),RecoveryReason::Unreachable),
        (librespot_core::Error::from(io::Error::from(io::ErrorKind::TimedOut)),RecoveryReason::Unreachable),
        (librespot_core::Error::unavailable(io::Error::other("certificate is not yet valid")),RecoveryReason::Clock),
        (librespot_core::Error::unavailable(io::Error::other("certificate has expired")),RecoveryReason::Clock),
        (HttpClientError::StatusCode(hyper::StatusCode::BAD_GATEWAY).into(),RecoveryReason::ServerError),
        (HttpClientError::RateLimited{retry_after:Duration::from_secs(3)}.into(),RecoveryReason::RateLimited),
        (serde_json::from_str::<serde_json::Value>("{").unwrap_err().into(),RecoveryReason::ServerError),
        (librespot_core::Error::unavailable("synthetic unclassified error"),RecoveryReason::Unknown),
    ] {
        let failure=Failure::core("access_point",error);
        assert_eq!(failure.recovery_reason,reason);assert!(failure.saved_auth_retry);
    }
}

#[cfg(feature="offline-native-catalog-test")]
#[tokio::test]
async fn malformed_http_response_is_a_retryable_server_error() {
    let error=librespot_core::http_client::offline_http::malformed_response_error().await;
    assert!(error.is_parse() || error.is_parse_status());
    let failure=Failure::core("login5",error.into());
    assert_eq!(failure.recovery_reason,RecoveryReason::ServerError);assert!(failure.saved_auth_retry);
}

#[tokio::test(start_paused = true)]
async fn premium_refusal_preempts_login5_but_disconnection_can_retry() {
    for premium in [false, true] {
        let session = Session::new(Default::default(), None);
        if premium {
            session.set_user_attribute("type", "free");
        } else {
            session.shutdown();
        }
        let start = tokio::time::Instant::now();
        let failure = login5_auth(&session).await.err().unwrap();
        assert_eq!(failure.auth_reason, premium.then_some("premium_required"));
        assert_eq!(failure.saved_auth_retry, !premium);
        assert_eq!(start.elapsed(), Duration::ZERO);
    }
}

#[cfg(feature = "offline-native-catalog-test")]
#[tokio::test(start_paused = true)]
async fn premium_refusal_cancels_an_inflight_login5_exchange() {
    use librespot_core::http_client::offline_http::{Event, HoldPoint};
    use librespot_protocol::clienttoken_http::{ClientTokenResponse, ClientTokenResponseType};
    use protobuf::Message;

    let mut client = ClientTokenResponse::new();
    client.response_type = ClientTokenResponseType::RESPONSE_GRANTED_TOKEN_RESPONSE.into();
    let granted = client.mut_granted_token();
    granted.token = "SYNTHETIC".into();
    granted.expires_after_seconds = 3600;
    granted.refresh_after_seconds = 3600;
    let (script, mut control) = Script::new(vec![
        Step {
            origin: "https://clienttoken.spotify.com/".parse().unwrap(),
            check: |_| true,
            reply: Reply::ok(client.write_to_bytes().unwrap()),
        },
        Step {
            origin: "https://login5.spotify.com/".parse().unwrap(),
            check: |_| true,
            reply: Reply::ok(bytes::Bytes::new()).expect_cancel(HoldPoint::Headers),
        },
    ]).unwrap();
    let session = Session::new_offline_http(SessionConfig::default(), script).unwrap();
    session.set_username("SYNTHETIC");
    session.set_auth_data(b"SYNTHETIC");
    tokio::time::timeout(Duration::from_secs(1), async {
        let login = login5_auth(&session);
        tokio::pin!(login);
        loop {
            tokio::select! {
                event = control.next_event() => {
                    if matches!(event.unwrap(), Event::Held {step: 1, point: HoldPoint::Headers}) {
                        break;
                    }
                }
                _ = &mut login => panic!("login finished before response hold"),
            }
        }
        let start = tokio::time::Instant::now();
        session.set_user_attribute("type", "free");
        let failure = login.await.err().unwrap();
        assert_eq!(failure.auth_reason, Some("premium_required"));
        assert!(!failure.saved_auth_retry);
        assert_eq!(start.elapsed(), Duration::ZERO);
        while !matches!(control.next_event().await.unwrap(),
            Event::Disconnected {step: 1, expected: true}) {}
        control.finish().await.unwrap();
    }).await.unwrap();
}
