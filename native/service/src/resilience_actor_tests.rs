use super::*;
use std::fs;
async fn until(mut predicate:impl FnMut()->bool) {
    let end=Instant::now()+Duration::from_secs(8);
    while !predicate() {assert!(Instant::now()<end,"actor fixture timed out");tokio::time::sleep(Duration::from_millis(5)).await;}
}
#[tokio::test(flavor="current_thread")]
async fn recoverable_failures_keep_the_actor_alive() {
    if std::env::var_os("DISC_RESILIENCE_ACTOR_CHILD").is_none() {
        let result=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","enrollment::resilience_actor_tests::recoverable_failures_keep_the_actor_alive","--nocapture"])
            .env("DISC_RESILIENCE_ACTOR_CHILD","1").output().unwrap();
        assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));return;
    }
    use std::os::unix::fs::PermissionsExt;
    let root=std::path::PathBuf::from("/dev/shm").join(format!("disc-resilience-{}",std::process::id()));
    for path in [root.clone(),root.join("vault"),root.join("scratch")] {fs::create_dir(&path).unwrap();fs::set_permissions(&path,fs::Permissions::from_mode(0o700)).unwrap();}
    assert!(crate::service_config::install(crate::service_config::Settings{state_dir:root.clone(),vault_dir:root.join("vault"),scratch_dir:root.join("scratch"),catalog_socket:root.join("catalog.sock"),audio_socket:root.join("audio.sock"),audio_helper:root.join("helper"),manage_audio_helper:false,discard_audio:true,persistent:true}).is_ok());
    for case in ["active_seek_logout","queued_seek_logout","queued_seek_stop","missing_key_logout","key_format_logout","permissions_logout","limit_logout","missing_key_authorize","key_format_authorize","permissions_authorize","limit_authorize","refusal_logout","refusal_authorize","premium_logout","premium_authorize","queued_save_logout","missing_page_result","helper_failure","close_timeout","accept","failed_vault_logout","erase_failure","logout_close_timeout","stale_cleanup"] {
        librespot_core::disc_eprintln!("resilience actor case: {case}");
        let vault=Vault::open(crate::service_config::vault_dir()).ok().unwrap();assert!(vault.save(&fixture_payload()).is_ok());drop(vault);
        if case=="failed_vault_logout" {
            let path=crate::service_config::vault_dir().join("credentials.vault");
            let mut bytes=fs::read(&path).unwrap();bytes[0]^=1;fs::write(path,bytes).unwrap();
        }
        let broken=case.starts_with("missing_key")||case.starts_with("key_format")||case.starts_with("permissions")||case.starts_with("limit");
        if case.starts_with("missing_key") {fs::remove_file(crate::service_config::vault_dir().join("key.bin")).unwrap();}
        if case.starts_with("key_format") {fs::write(crate::service_config::vault_dir().join("key.bin"),b"bad").unwrap();}
        if case.starts_with("permissions") {fs::set_permissions(crate::service_config::vault_dir().join("credentials.vault"),fs::Permissions::from_mode(0o644)).unwrap();}
        if case.starts_with("limit") {fs::write(crate::service_config::vault_dir().join("credentials.vault"),vec![0;30000]).unwrap();}
        let stale=crate::service_config::vault_dir().join(format!(".vault-{}","a".repeat(32)));
        if case=="stale_cleanup" {fs::write(&stale,[]).unwrap();fs::set_permissions(&stale,fs::Permissions::from_mode(0o600)).unwrap();}
        let (release,gate)=tokio::sync::oneshot::channel();
        let seek_case = case.contains("_seek_");
        let fixture=Arc::new(Mutex::new(epoch_recovery::Fixture{
            paused_track:seek_case.then(Default::default),
            skip_player:!seek_case && !matches!(case,"premium_logout"|"premium_authorize"|"helper_failure"|"close_timeout"|"logout_close_timeout"),
            premium_on_pairing:case=="premium_authorize",
            paging:case=="missing_page_result",missing_page_result:case=="missing_page_result",
            erase_failure:case=="erase_failure",logout_close_timeout:case=="logout_close_timeout",
            refuse:case.starts_with("refusal"),latch_invalid_failure:case=="helper_failure",close_timeout:case=="close_timeout",
            paging_poll_gate:if seek_case || case=="queued_save_logout"{Some(gate)}else{None},
            accept_errors:if case=="accept"{[libc::EMFILE,libc::ENOMEM,libc::ENOBUFS,libc::ECONNABORTED,libc::EINTR].into()}else{Default::default()},..Default::default()}));
        let counts=Arc::new(Mutex::new(Stats::default()));let(stop,stopped)=watch::channel(false);
        {
            let mut service=Box::pin(supervise_epochs(counts.clone(),Some(fixture.clone()),stopped));
            let driver=async {
                let current=||fixture.lock().unwrap().epoch_states.last().cloned();
                until(||current().is_some_and(|s|{let s=s.lock().unwrap();!s.busy&&(s.grant_present||s.phase=="signed_out"||((broken||case=="failed_vault_logout")&&s.error==Some("vault_failed")))})).await;
                let state=current().unwrap();
                let send=|value|recovery_fixtures::request(value);
                let id=state.lock().unwrap().instance.clone();
                if broken {
                    assert_eq!(state.lock().unwrap().error,Some("vault_failed"));
                    let command=if case.ends_with("authorize"){"authorize"}else{"logout"};
                    let mut request=json!({"v":8,"command":command,"instance_id":id});
                    if command=="logout" {request["generation"]=json!(0);}
                    let reply=send(request).await.ok().unwrap();assert_eq!(reply["accepted"],true,"{reply}");
                    if command=="logout" {until(||counts.lock().unwrap().logout_completed).await;}
                    else {until(||!crate::service_config::vault_dir().join("credentials.vault").exists()).await;}
                } else if case.starts_with("premium_") {
                    let active = fixture.lock().unwrap().active.clone().unwrap();
                    active.set_user_attribute("type", "premium");
                    assert!(!active.is_invalid());
                    active.set_user_attribute("type", "free");
                    assert!(active.is_invalid());
                    until(|| current().is_some_and(|s| {
                        let s = s.lock().unwrap();
                        s.instance != id && s.phase == "signed_out" && !s.busy
                    })).await;
                    let state = current().unwrap();
                    let new_id = state.lock().unwrap().instance.clone();
                    for version in [7, 8] {
                        let plain = send(json!({"v":version,"command":"status"})).await.ok().unwrap();
                        assert!(plain["state"]["error"].is_null());
                        assert_eq!(plain["state"]["grant_present"], false);
                    }
                    let reason = send(json!({"v":8,"command":"status","auth_reason":1})).await.ok().unwrap();
                    assert_eq!(reason["state"]["error"], "premium_required");
                    assert_eq!(reason["state"]["authorization"]["phase"], "idle");
                    assert!(crate::service_config::vault_dir().join("credentials.vault").exists());
                    {
                        let f = fixture.lock().unwrap();
                        assert_eq!((f.attempts, f.sessions, f.joins, f.backoffs), (1, 1, 1, 0));
                    }
                    let mut action = json!({"v":8,"command":"authorize","instance_id":new_id});
                    if case == "premium_logout" {
                        action["command"] = json!("logout");
                        action["generation"] = json!(0);
                    }
                    let reply = send(action).await.ok().unwrap();
                    assert_eq!(reply["accepted"], true);
                    until(|| !crate::service_config::vault_dir().join("credentials.vault").exists()).await;
                    if case == "premium_authorize" {
                        until(|| {
                            let s = state.lock().unwrap();
                            s.authorization.id != 0 && s.phase == "signed_out" && !s.busy
                        }).await;
                        let status = send(json!({"v":8,"command":"status","auth_reason":1})).await.ok().unwrap();
                        assert_eq!(status["state"]["error"], "premium_required");
                        assert_eq!(status["state"]["authorization"]["phase"], "error");
                        assert!(!crate::service_config::vault_dir().join("credentials.vault").exists());
                        let logout = send(json!({"v":8,"command":"logout","instance_id":new_id,"generation":0})).await.ok().unwrap();
                        assert_eq!(logout["accepted"], true);
                    }
                    until(|| counts.lock().unwrap().logout_completed).await;
                } else if case.starts_with("refusal") {
                    let plain=send(json!({"v":8,"command":"status"})).await.ok().unwrap();
                    assert!(plain["state"]["error"].is_null());assert_eq!(plain["state"]["authorization"]["phase"],"idle");
                    assert_eq!(send(json!({"v":8,"command":"status","auth_reason":1})).await.ok().unwrap()["state"]["error"],"credentials_refused");
                    let old=send(json!({"v":7,"command":"info"})).await.ok().unwrap();assert!(old["info"]["capabilities"].get("auth_recovery").is_none());
                    let new=send(json!({"v":8,"command":"info"})).await.ok().unwrap();assert_eq!(new["info"]["capabilities"]["auth_recovery"],1);
                    let command=if case=="refusal_logout"{"logout"}else{"authorize"};
                    let mut request=json!({"v":8,"command":command,"instance_id":id});
                    if command=="logout" {request["generation"]=json!(0);}
                    let reply=send(request).await.ok().unwrap();assert_eq!(reply["accepted"],true,"{reply}");
                    until(||!crate::service_config::vault_dir().join("credentials.vault").exists()).await;
                    if command=="logout" {until(||{let s=state.lock().unwrap();s.phase=="signed_out"&&!s.control_queued}).await;}
                } else if case=="missing_page_result" {
                    let reply=send(json!({"v":8,"command":"search","query":"offline"})).await.ok().unwrap();
                    assert_eq!(reply["accepted"],true);
                    until(||{let s=state.lock().unwrap();!s.busy&&s.error==Some("operation_failed")}).await;
                    let status=send(json!({"v":8,"command":"status"})).await.ok().unwrap();
                    assert_eq!(status["state"]["grant_present"],true);
                    let retry=send(json!({"v":8,"command":"search","query":"offline"})).await.ok().unwrap();
                    assert_eq!(retry["accepted"],true);
                    until(||{let s=state.lock().unwrap();!s.busy&&s.phase=="ready"}).await;
                    assert_eq!(state.lock().unwrap().tracks.len(),20);
                } else if seek_case {
                    until(||fixture.lock().unwrap().paging_gate_waiting).await;
                    let generation = {
                        let mut s = state.lock().unwrap();
                        s.refresh();
                        assert_eq!(s.playback.phase, "paused");
                        s.playback.generation
                    };
                    let source = fixture.lock().unwrap().paused_track.clone().unwrap();
                    let active = case == "active_seek_logout";
                    let mut release = Some(release);
                    let before = source.reads();
                    if active {
                        source.throttle(60_000);
                    }
                    for position in [2900, 1500] {
                        let reply = send(json!({"v":8,"command":"seek","instance_id":id,
                            "generation":generation,"position_ms":position})).await.ok().unwrap();
                        assert_eq!(reply["accepted"], true, "{reply}");
                        if active && position == 2900 {
                            release.take().unwrap().send(()).unwrap();
                            until(||source.reads() > before).await;
                            assert!(state.lock().unwrap().seek_target.is_none());
                        }
                    }
                    assert_eq!(state.lock().unwrap().seek_target, Some((generation, 1500)));
                    let logout = case.ends_with("logout");
                    let command = if logout { "logout" } else { "stop" };
                    let reply = send(json!({"v":8,"command":command,"instance_id":id,
                        "generation":generation})).await.ok().unwrap();
                    assert_eq!(reply["accepted"], true, "{reply}");
                    if let Some(release) = release {
                        release.send(()).unwrap();
                    }
                    until(||{
                        let s = state.lock().unwrap();
                        !s.busy && !s.control_queued
                    }).await;
                    let status = send(json!({"v":8,"command":"status"})).await.ok().unwrap();
                    assert_eq!(status["state"]["playback"]["failed"], false, "{case}: {status}");
                    assert_eq!(status["state"]["grant_present"], !logout);
                    assert!(state.lock().unwrap().seek_target.is_none());
                    if active {
                        assert!(source.cancelled());
                    }
                    if logout {
                        assert_eq!(status["state"]["phase"], "signed_out");
                        assert!(fs::read_dir(crate::service_config::vault_dir()).unwrap().next().is_none());
                    } else {
                        assert_eq!(status["state"]["playback"]["phase"], "stopped");
                    }
                } else if case=="queued_save_logout" {
                    until(||fixture.lock().unwrap().paging_gate_waiting).await;
                    {
                        let mut s=state.lock().unwrap();s.queue.enabled=true;s.playback.generation=7;s.playback.phase="playing";
                        s.tracks_mut().push(Row{art:Default::default(),uri:"spotify:track:0000000000000000000001".into(),title:"Synthetic".into(),artist:"Synthetic".into(),duration_ms:None});
                        assert!(queue_actor::seed(&mut s,0,None,None).is_ok());
                    }
                    let saved=send(json!({"v":8,"command":"save","instance_id":id,"generation":7,"saved":true})).await.ok().unwrap();assert_eq!(saved["accepted"],true,"{saved}");
                    let reply=send(json!({"v":8,"command":"logout","instance_id":id,"generation":7})).await.ok().unwrap();assert_eq!(reply["accepted"],true);
                    release.send(()).unwrap();
                    until(||counts.lock().unwrap().logout_completed).await;
                    assert_eq!(state.lock().unwrap().phase,"signed_out");assert!(fs::read_dir(crate::service_config::vault_dir()).unwrap().next().is_none());
                } else if matches!(case,"helper_failure"|"close_timeout") {
                    fixture.lock().unwrap().active.as_ref().unwrap().shutdown();
                    until(||fixture.lock().unwrap().epoch_states.len()>=2).await;
                    until(||current().is_some_and(|s|s.lock().unwrap().grant_present)).await;
                    let status=send(json!({"v":8,"command":"status"})).await.ok().unwrap();
                    assert_eq!(status["state"]["playback"]["failed"],true,"{status}");assert_eq!(status["state"]["grant_present"],true);
                } else if matches!(case,"failed_vault_logout"|"erase_failure"|"logout_close_timeout") {
                    let reply=send(json!({"v":8,"command":"logout","instance_id":id,"generation":0})).await.ok().unwrap();assert_eq!(reply["accepted"],true,"{reply}");
                    if case=="failed_vault_logout" {until(||counts.lock().unwrap().logout_completed).await;}
                    else {
                        until(||state.lock().unwrap().error==Some("logout_failed")).await;
                        let plain=send(json!({"v":8,"command":"status"})).await.ok().unwrap();
                        assert_eq!(plain["state"]["phase"],"signed_out");assert!(plain["state"]["error"].is_null());
                        assert_eq!(plain["state"]["authorization"]["phase"],"idle");
                        let reason=send(json!({"v":8,"command":"status","auth_reason":1})).await.ok().unwrap();
                        assert_eq!(reason["state"]["error"],"logout_failed");
                        let retry=if case=="logout_close_timeout" {json!({"v":8,"command":"authorize","instance_id":id})}
                            else {json!({"v":8,"command":"logout","instance_id":id,"generation":0})};
                        let reply=send(retry).await.ok().unwrap();assert_eq!(reply["accepted"],true,"{reply}");
                        until(||!crate::service_config::vault_dir().join("credentials.vault").exists()).await;
                    }
                } else {
                    if case=="stale_cleanup" {assert!(!stale.exists());}
                    until(||fixture.lock().unwrap().accept_errors.is_empty()).await;
                    assert_eq!(send(json!({"v":8,"command":"status"})).await.ok().unwrap()["ok"],true);
                }
            };
            tokio::pin!(driver);
            tokio::select! { _=&mut driver=>{},result=&mut service=>panic!("{case}: service exited early: {:?}",result.err().map(|e|(e.phase,e.kind))) }
            stop.send_replace(true);assert!(service.await.is_ok(),"{case}: shutdown failed");
        }
        // Generated fixture data only; never an account vault.
        if crate::service_config::vault_dir().join("key.bin").exists(){Vault::open_existing(crate::service_config::vault_dir()).ok().unwrap().remove().ok().unwrap();}
        fixture.lock().unwrap().epoch_states.clear();
    }
    fs::remove_dir_all(root).unwrap();
}
