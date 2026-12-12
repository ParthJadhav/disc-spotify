//! In-memory requests only. The script rejects duplicate connections.
use super::*;
use librespot_core::http_client::offline_http::{Control, Event, HoldPoint, Reply, Script, Step};
use librespot_protocol::{
    clienttoken_http::{ClientTokenResponse, ClientTokenResponseType},
    login5::{LoginError, LoginOk, LoginResponse, login_response::Response},
};
use protobuf::Message;

fn client() -> Step {
    client_with_lifetime(3600)
}

fn client_with_lifetime(lifetime: i32) -> Step {
    client_with_deadlines(lifetime, 3600)
}

fn client_with_deadlines(lifetime: i32, expires: i32) -> Step {
    let mut response = ClientTokenResponse::new();
    response.response_type = ClientTokenResponseType::RESPONSE_GRANTED_TOKEN_RESPONSE.into();
    let granted = response.mut_granted_token();
    granted.token = "fixture".into();
    granted.expires_after_seconds = expires;
    granted.refresh_after_seconds = lifetime;
    Step {
        origin: "https://clienttoken.spotify.com/".parse().unwrap(),
        check: |_| true,
        reply: Reply::ok(response.write_to_bytes().unwrap()),
    }
}

fn login() -> Step {
    login_with_lifetime(3600)
}

fn login_with_lifetime(lifetime: i32) -> Step {
    let mut response = LoginResponse::new();
    response.response = Some(Response::Ok(LoginOk {
        access_token: "test-only".into(),
        access_token_expires_in: lifetime,
        ..Default::default()
    }));
    Step {
        origin: "https://login5.spotify.com/".parse().unwrap(),
        check: |_| true,
        reply: Reply::ok(response.write_to_bytes().unwrap()),
    }
}

fn fixture(steps: Vec<Step>) -> (Session, Control) {
    let (script, control) = Script::new(steps).unwrap();
    let session = Session::new_offline_http(SessionConfig::default(), script).unwrap();
    session.set_username("SYNTHETIC");
    session.set_auth_data(b"SYNTHETIC");
    (session, control)
}

#[tokio::test(start_paused = true)]
async fn elapsed_time_expires_both_caches_once_without_wall_time_advancing() {
    for (refresh, expires) in [(60, 3600), (3600, 60)] {
        let (session, mut control) = fixture(vec![
            client_with_deadlines(refresh, expires),
            login_with_lifetime(60),
            client(),
            login(),
        ]);
        let token = session.login5().auth_token().await.unwrap();
        tokio::time::advance(Duration::from_secs(49)).await;
        assert!(!token.is_expired());
        session.spclient().client_token().await.unwrap();
        session.login5().auth_token().await.unwrap();
        // Ten seconds of headroom, including the exact refresh boundary.
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(token.is_expired());
        let (access, client, other) = tokio::join!(
            session.login5().auth_token(),
            session.spclient().client_token(),
            session.login5().auth_token()
        );
        assert_eq!(access.unwrap().expires_in, Duration::from_secs(3600));
        assert!(client.is_ok());
        assert!(other.is_ok());
        control.finish().await.unwrap();
        session.shutdown();
    }
}

#[tokio::test(start_paused = true)]
async fn invalid_lifetimes_do_not_grant_extra_cache_time() {
    for (refresh, expires) in [(-1, 3600), (3600, 0), (3600, -1)] {
        let (session, mut control) = fixture(vec![
            client_with_deadlines(refresh, expires),
            login_with_lifetime(-1),
            client(),
            login(),
        ]);
        let token = session.login5().auth_token().await.unwrap();
        assert!(token.is_expired());
        let fresh = session.login5().auth_token().await.unwrap();
        assert!(!fresh.is_expired());
        control.finish().await.unwrap();
        session.shutdown();
    }
}

#[tokio::test(start_paused = true)]
async fn login_retry_waits_after_a_transient_reply_and_stops_on_shutdown() {
    for shutdown in [false, true] {
        let mut response = LoginResponse::new();
        response.response = Some(Response::Error(LoginError::TRY_AGAIN_LATER.into()));
        let transient = Step {
            reply: Reply::ok(response.write_to_bytes().unwrap()),
            ..login()
        };
        let mut steps = vec![client(), transient];
        if !shutdown {
            steps.push(login());
        }
        let (session, mut control) = fixture(steps);
        let start = tokio::time::Instant::now();
        let refresh = session.login5().auth_token();
        tokio::pin!(refresh);
        if shutdown {
            tokio::select! {
                _ = &mut refresh => panic!("unexpected early completion"),
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
            session.shutdown();
            assert!(refresh.await.is_err());
            assert_eq!(start.elapsed(), Duration::from_secs(2));
        } else {
            assert!(refresh.await.is_ok());
            assert!(start.elapsed() > Duration::from_secs(3));
            assert!(start.elapsed() <= Duration::from_millis(3500));
            session.shutdown();
        }
        control.finish().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn concurrent_refresh_needs_one_request_per_token() {
    for warm_client in [false, true] {
        let (session, mut control) = fixture(vec![client(), login()]);
        if warm_client {
            session.spclient().client_token().await.unwrap();
        }
        let mut jobs = tokio::task::JoinSet::new();
        for index in 0..32 {
            let session = session.clone();
            jobs.spawn(async move {
                if index % 2 == 0 {
                    assert!(session.spclient().client_token().await.unwrap() == "fixture");
                }
                let token = session.login5().auth_token().await.unwrap();
                assert!(token.access_token == "test-only");
                assert!(session.spclient().client_token().await.unwrap() == "fixture");
            });
        }
        while let Some(job) = jobs.join_next().await {
            job.unwrap();
        }
        control.finish().await.unwrap();
        session.shutdown();
    }
}

#[tokio::test(start_paused = true)]
async fn concurrent_failure_preserves_cause_then_next_call_can_retry() {
    let mut failed = login();
    failed.reply = Reply::response(hyper::StatusCode::SERVICE_UNAVAILABLE, vec![]);
    let (session, mut control) = fixture(vec![client(), failed, login()]);
    let (a, b) = tokio::join!(session.login5().auth_token(), session.login5().auth_token());
    for result in [a, b] {
        let failure = Failure::core("login5", result.err().unwrap());
        assert!(failure.saved_auth_retry);
        assert_eq!(failure.recovery_reason, RecoveryReason::ServerError);
    }
    assert!(session.login5().auth_token().await.is_ok());
    control.finish().await.unwrap();
    session.shutdown();
}

#[tokio::test(start_paused = true)]
async fn cancelled_refresh_releases_waiters_and_shutdown_stops_all_requests() {
    for shutdown in [false, true] {
        let mut held = client();
        held.reply = held.reply.expect_cancel(HoldPoint::Headers);
        let mut steps = vec![held];
        if !shutdown {
            steps.extend([client(), login()]);
        }
        let (session, mut control) = fixture(steps);
        let first = session.clone();
        let owner = tokio::spawn(async move { first.spclient().client_token().await });
        tokio::time::timeout(Duration::from_secs(1), async {
            while !matches!(
                control.next_event().await.unwrap(),
                Event::Held { step: 0, .. }
            ) {}
            let waiter = session.login5().auth_token();
            tokio::pin!(waiter);
            tokio::select! {
                biased;
                _ = &mut waiter => panic!("second caller did not wait"),
                _ = tokio::task::yield_now() => {}
            }
            if shutdown {
                session.shutdown();
                assert!(owner.await.unwrap().is_err());
                assert!(waiter.await.is_err());
            } else {
                owner.abort();
                assert!(owner.await.is_err());
                while !matches!(
                    control.next_event().await.unwrap(),
                    Event::Disconnected {
                        step: 0,
                        expected: true
                    }
                ) {}
                assert!(waiter.await.is_ok());
            }
            control.finish().await.unwrap();
        })
        .await
        .unwrap();
        session.shutdown();
    }
}

#[tokio::test(start_paused = true)]
async fn shared_rate_limit_and_malformed_reply_preserve_recovery_evidence() {
    let mut limited = client();
    limited.reply = Reply::response(hyper::StatusCode::TOO_MANY_REQUESTS, vec![]);
    limited
        .reply
        .headers
        .insert("Retry-After", "25".parse().unwrap());
    let mut malformed = client();
    malformed.reply = Reply::ok(vec![0xff]);
    let (session, mut control) = fixture(vec![limited, malformed, client(), login()]);
    for delay in [25, 0] {
        let (a, b) = tokio::join!(
            session.login5().auth_token(),
            session.spclient().client_token()
        );
        for error in [a.err().unwrap(), b.err().unwrap()] {
            let failure = Failure::core("login5", error);
            assert!(failure.saved_auth_retry);
            assert_eq!(failure.retry_after, Duration::from_secs(delay));
            assert_eq!(
                failure.recovery_reason,
                if delay == 0 {
                    RecoveryReason::ServerError
                } else {
                    RecoveryReason::RateLimited
                }
            );
        }
        tokio::time::advance(Duration::from_secs(delay)).await;
    }
    assert!(session.login5().auth_token().await.is_ok());
    session.set_auth_data(&[]);
    assert!(session.login5().auth_token().await.is_err());
    session.shutdown();
    assert!(session.spclient().client_token().await.is_err());
    control.finish().await.unwrap();
}

#[tokio::test]
async fn cached_calls_keep_network_futures_out_of_catalog_and_player_stacks() {
    let (session, mut control) = fixture(vec![client(), login()]);
    let client_bytes = std::mem::size_of_val(&session.spclient().client_token());
    let login_bytes = std::mem::size_of_val(&session.login5().auth_token());
    println!("refresh caller state in bytes: client={client_bytes}, login={login_bytes}");
    assert!(client_bytes < 2048 && login_bytes < 2048);
    assert!(session.login5().auth_token().await.is_ok());
    control.finish().await.unwrap();
    session.shutdown();
}

#[tokio::test]
async fn detached_managers_cannot_use_a_cached_token() {
    let (session, mut control) = fixture(vec![client(), login()]);
    let login = session.login5().clone();
    let spclient = session.spclient().clone();
    assert!(login.auth_token().await.is_ok());
    control.finish().await.unwrap();
    drop(session);
    assert!(spclient.client_token().await.is_err());
    assert!(login.auth_token().await.is_err());
}

#[tokio::test(start_paused = true)]
async fn shutdown_during_client_refresh_cannot_fall_back_to_an_authenticated_request() {
    let resolve = Step {
        origin: "https://apresolve.spotify.com/".parse().unwrap(),
        check: |_| true,
        reply: Reply::ok(br#"{"accesspoint":["ap.invalid:443"],"dealer":["dealer.invalid:443"],"spclient":["sp.invalid:443"]}"#.to_vec()),
    };
    let mut held = client();
    held.reply = held.reply.expect_cancel(HoldPoint::Headers);
    let (session, mut control) = fixture(vec![client_with_lifetime(0), login(), resolve, held]);
    assert!(session.login5().auth_token().await.is_ok());
    tokio::time::timeout(Duration::from_secs(1), async {
        let request = session
            .spclient()
            .request(&hyper::Method::GET, "/test", None, None);
        tokio::pin!(request);
        loop {
            tokio::select! {
                event = control.next_event() => {
                    if matches!(event.unwrap(), Event::Held { step: 3, .. }) {
                        break;
                    }
                }
                _ = &mut request => panic!("request ended before client refresh"),
            }
        }
        session.shutdown();
        let error = request.await.err().unwrap();
        assert!(error.error.is::<librespot_core::session::SessionError>());
        while !matches!(
            control.next_event().await.unwrap(),
            Event::Disconnected {
                step: 3,
                expected: true
            }
        ) {}
        control.finish().await.unwrap();
    })
    .await
    .unwrap();
}
