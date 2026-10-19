//! Same exact native STATUS fixtures are consumed by the unchanged C parser.
use super::*;
use crate::RecoveryReason;

fn context(reason:RecoveryReason)->Arc<epoch_recovery::Context> {
    let (_,global)=watch::channel(false);let (local,_)=watch::channel(false);
    let fixture=Arc::new(Mutex::new(epoch_recovery::Fixture {network:Some(reason!=RecoveryReason::NoNetwork),..Default::default()}));
    let mut c=epoch_recovery::Context::new(None,Duration::ZERO,Some(fixture),global,local);
    c.min_delay=if reason==RecoveryReason::RateLimited {Duration::from_secs(3)}else{Duration::ZERO};
    c.inherit((reason==RecoveryReason::NoNetwork,0));
    *c.diagnostics.lock().unwrap()=(reason,3);Arc::new(c)
}
fn wire(shared:&Shared,counts:&Counters,detail:bool)->Value {
    let request=if detail {json!({"v":8,"command":"status","detail":1})}else{json!({"v":8,"command":"status"})};
    serde_json::to_value(status_reply(serde_json::from_value(request).unwrap(),shared,counts)).unwrap()
}
fn fixture(name:&str,detail:bool)->Value {
    let path=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(format!("{name}-{}.json",if detail{"detail"}else{"default"}));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
#[test]
fn every_recovery_reason_is_request_local_and_matches_c_fixtures() {
    for (name,reason) in [("no_network",RecoveryReason::NoNetwork),("clock",RecoveryReason::Clock),
        ("dns",RecoveryReason::Dns),("unreachable",RecoveryReason::Unreachable),
        ("rate_limited",RecoveryReason::RateLimited),("server_error",RecoveryReason::ServerError),
        ("session_lost",RecoveryReason::SessionLost),("unknown",RecoveryReason::Unknown)] {
        let c=context(reason);
        let shared=Arc::new(Mutex::new(State::new("a".repeat(32),7)));
        let counts=Arc::new(Mutex::new(Stats::default()));
        {let mut s=shared.lock().unwrap();s.phase="recovering";s.recovery_context=Some(c.clone());}
        for detail in [false,true,false] {
            assert_eq!(wire(&shared,&counts,detail),fixture(&format!("recovery-{name}"),detail),"{name}");
        }
        // The same classified cause is projected during track restoration.
        {let s=shared.lock().unwrap();c.resume.lock().unwrap().saved=Some(epoch_recovery::Resume {
            queue:s.queue.clone(),view:PlaybackView::default(),attempts:0,deadline:Instant::now()+Duration::from_secs(600),
            play_sent:false,auto_play_until:Instant::now()+Duration::from_secs(120),
        });}
        assert_eq!(wire(&shared,&counts,true)["state"]["reconnecting_reason"],name);
        assert!(wire(&shared,&counts,false)["state"].get("reconnecting_reason").is_none());
        let mut state=shared.lock().unwrap();let legacy=reply(&mut state,Ok(false));
        assert!(legacy["state"]["recovery"].get("reason").is_none());
    }
}
#[test]
fn every_playback_failure_matches_c_fixtures_and_is_opt_in() {
    for reason in ["helper","decoder","sink","network","unavailable","unknown"] {
        let shared=Arc::new(Mutex::new(State::new("a".repeat(32),7)));
        let counts=Arc::new(Mutex::new(Stats::default()));
        {let mut s=shared.lock().unwrap();s.phase="ready";s.busy=false;s.grant_present=true;
            s.playback.phase="failed";s.playback.failed=true;s.playback.failure=Some(reason);}
        for detail in [false,true,false] {assert_eq!(wire(&shared,&counts,detail),fixture(&format!("playback-{reason}"),detail));}
    }
}
#[test]
fn detail_validation_is_strict_and_independent_of_auth_reason() {
    for value in [json!(0),json!(2),json!(null),json!(true),json!("1"),json!(1.0),json!(-1)] {
        let request=serde_json::from_value::<Request>(json!({"v":8,"command":"status","detail":value}));
        assert!(request.is_err() || request.unwrap().validate().is_err());
    }
    for (v,command) in [(7,"status"),(7,"info"),(8,"completion"),(8,"authorize"),(8,"recovery_retry")] {
        assert!(serde_json::from_value::<Request>(json!({"v":v,"command":command,"detail":1})).unwrap().validate().is_err());
    }
    for command in ["status","info"] {assert!(serde_json::from_value::<Request>(json!({"v":8,"command":command,"detail":1})).unwrap().validate().is_ok());}
    assert!(serde_json::from_value::<Request>(json!({"v":8,"command":"status","detail":1,"auth_reason":1})).unwrap().validate().is_ok());
    assert!(matches!(parse_incoming(br#"{"v":8,"command":"status","detail":1,"detail":1}"#).unwrap(),Incoming::Invalid(_)));
}
#[test]
fn failed_attempts_saturate_and_reset_on_authenticated_session() {
    let c=context(RecoveryReason::Unknown);
    *c.diagnostics.lock().unwrap()=(RecoveryReason::Unknown,u32::MAX);
    c.failed_attempt(&Failure::new("access_point",4));
    assert_eq!(c.detailed_hint().attempts,Some(u32::MAX));
    c.mark_authenticated();assert_eq!(c.detailed_hint().attempts,Some(0));
    assert_eq!(c.reason(),RecoveryReason::Unknown);
}
#[test]
fn process_uptime_survives_session_epoch_and_is_monotonic() {
    let first=crate::diagnostics::process_uptime_ms();
    let _=State::new("a".repeat(32),1);let _=State::new("b".repeat(32),1);
    assert!(crate::diagnostics::process_uptime_ms()>=first);
}

#[test]
fn info_gates_capabilities_and_uptime_by_version_and_request() {
    let shared=Arc::new(Mutex::new(State::new("a".repeat(32),7)));
    let counts=Arc::new(Mutex::new(Stats::default()));
    let (jobs,_)=mpsc::channel(1);let (controls,_)=mpsc::channel(1);let (cancel,_)=watch::channel(None);
    for (v,detail) in [(7,false),(8,false),(8,true)] {
        let mut value=json!({"v":v,"command":"info"});if detail {value["detail"]=json!(1);}
        let reply=dispatch(serde_json::from_value(value).unwrap(),&shared,&jobs,&controls,&cancel,&counts);
        let info=&reply["info"];
        for flag in ["status_detail","recovery_reason","reconnecting_reason","playback_failure","process_uptime"] {
            assert_eq!(info["capabilities"].get(flag).is_some(),v==8);
        }
        assert_eq!(info.get("uptime_ms").is_some(),detail);
        if detail {assert!(info["uptime_ms"].as_u64().is_some());}
        assert!(info.get("started_at_boot").is_none());
    }
}

#[test]
fn classified_restore_errors_reach_status_and_preserve_retry_floor_without_auth_attempts() {
    use librespot_core::http_client::HttpClientError;
    let c=context(RecoveryReason::SessionLost);
    let shared=Arc::new(Mutex::new(State::new("a".repeat(32),7)));
    let counts=Arc::new(Mutex::new(Stats::default()));
    {let mut s=shared.lock().unwrap();s.phase="recovering";s.recovery_context=Some(c.clone());
        c.resume.lock().unwrap().saved=Some(epoch_recovery::Resume {
            queue:s.queue.clone(),view:PlaybackView::default(),attempts:0,deadline:Instant::now()+Duration::from_secs(600),
            play_sent:false,auto_play_until:Instant::now()+Duration::from_secs(120),
        });}
    c.mark_authenticated();
    for (error,reason) in [
        (librespot_core::Error::from(std::io::Error::new(std::io::ErrorKind::NotConnected,"failed to lookup address: synthetic resolver")),"dns"),
        (HttpClientError::RateLimited{retry_after:Duration::from_secs(4)}.into(),"rate_limited"),
        (HttpClientError::StatusCode(hyper::StatusCode::BAD_GATEWAY).into(),"server_error"),
    ] {
        let failure=Failure::core("metadata",error);
        assert!(epoch_recovery::restore_retryable(&failure));
        c.record_failure(&failure);c.restore_failed();
        let status=wire(&shared,&counts,true);
        assert_eq!(status["state"]["recovery"]["reason"],reason);
        assert_eq!(status["state"]["reconnecting_reason"],reason);
        assert_eq!(status["state"]["recovery"]["attempts"],0);
        if reason=="rate_limited" {assert_eq!(status["state"]["recovery"]["retry_after_ms"],4000);assert_eq!(c.retry_floor(),Duration::from_secs(4));}
    }
}
