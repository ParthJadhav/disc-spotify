use super::*;

fn ready() -> Shared {
    let mut state=State::new("a".repeat(32),10);
    state.grant_present=true;state.authorization.phase="complete";
    state.busy=false;state.phase="ready";state.work=WorkKind::None;
    state.playback_enabled=true;state.playback.generation=12;
    state.tracks_mut().push(Row{art:Default::default(),uri:"spotify:track:0000000000000000000001".into(),
        title:"Synthetic".into(),artist:"Fixture".into(),duration_ms:Some(1000)});
    state.query="synthetic query".into();state.paging_qualified=true;state.has_more=true;
    state.library=Some(Arc::new(catalog::library_browser::View{filter_root:None,view:"playlist_tracks",title:"Synthetic playlist".into(),
        entries:vec![],can_previous:true,can_back:true,scanning:false}));
    Arc::new(Mutex::new(state))
}
fn channels() -> (mpsc::Sender<Job>,mpsc::Receiver<Job>,mpsc::Sender<Control>,mpsc::Receiver<Control>,watch::Sender<Option<u64>>) {
    let (jobs,rx)=mpsc::channel(1);let (controls,cx)=mpsc::channel(1);let (cancel,_)=watch::channel(None);
    (jobs,rx,controls,cx,cancel)
}
fn req(command:&str,generation:u64)->Request {
    let mut value=json!({"v":7,"command":command,"instance_id":"a".repeat(32),"generation":generation});
    if command=="select"{value.as_object_mut().unwrap().remove("instance_id");value["index"]=json!(0);}
    serde_json::from_value(value).unwrap()
}

pub(crate) async fn verify_failed_stop_logout(player: ResidentPlayer) {
    let handle = player.handle();
    let playback = handle.snapshot().ok().unwrap();
    assert!(playback.failed && playback.control_pending && !playback.sink_running);
    let state = ready();
    state.lock().unwrap().playback_handle = Some(handle.clone());
    let (jobs, mut queued, controls, mut pending, cancel) = channels();
    let counts = Arc::new(Mutex::new(Stats::default()));
    let send = |request| dispatch(request, &state, &jobs, &controls, &cancel, &counts);
    assert_eq!(send(req("resume", playback.generation))["accepted"], false);
    assert_eq!(send(req("logout", playback.generation))["accepted"], false);
    assert!(state.lock().unwrap().playback.control_pending);
    let mut owner = Some(player);
    while owner.is_some() {
        poll_failed_stop(&mut owner, &state).ok().unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let retired = state.lock().unwrap().playback;
    assert!(retired.failed && retired.join_complete);
    assert!(!retired.control_pending && !retired.sink_running);
    assert_eq!(retired.generation, playback.generation);
    let end = send(serde_json::from_value(json!({"v":7,"command":"completion"})).unwrap());
    let end = &end["completion"];
    assert_eq!(end["terminal_observed"], true);
    assert_eq!(end["failed"], true);
    assert_eq!(end["reason"], "sink_stop_failure");
    assert_eq!(end["generation"], playback.generation);
    assert_eq!(end["pcm_samples"], playback.pcm_samples);
    assert_eq!(end["sink_stop_ack"], false);
    assert_eq!(end["helper_stop_ack"], false);
    assert_eq!(send(req("logout", playback.generation + 1))["accepted"], false);
    assert!(pending.try_recv().is_err());
    assert_eq!(send(req("logout", playback.generation))["accepted"], true);
    assert!(matches!(pending.try_recv().unwrap().kind, ControlKind::Logout));
    {
        // The worker took Logout. An erase failure removes the playback
        // handle before the next poll and enables a same-generation retry.
        let mut s = state.lock().unwrap();
        s.clear();
        s.auth_phase("error", false);
        s.phase = "signed_out";
        s.grant_present = false;
        s.enrollment_allowed = true;
        s.refused_grant = true;
        s.error = Some("logout_failed");
        s.playback_handle = None;
        s.control_queued = false;
        s.refresh();
        assert!(!s.playback.control_pending && s.playback.join_complete);
    }
    assert_eq!(send(req("logout", playback.generation))["accepted"], true);
    assert!(matches!(pending.try_recv().unwrap().kind, ControlKind::Logout));
    assert!(queued.try_recv().is_err());
}
#[test]
fn failure_keeps_auth_catalog_library_and_generation() {
    let state=ready();let mut s=state.lock().unwrap();
    let before=serde_json::to_value(&*s).unwrap();
    s.playback_failed();s.refresh();let after=serde_json::to_value(&*s).unwrap();
    for field in ["grant_present","authorization","generation","query","tracks","has_more","paging_qualified","library","phase","error"] {
        assert_eq!(before[field],after[field],"{field}");
    }
    assert_eq!(after["playback"]["phase"],"failed");
    assert_eq!(after["playback"]["failed"],true);
    assert_eq!(after["playback"]["sink_running"],false);
}
#[test]
fn failed_status_never_enqueues_retry_or_select() {
    let state=ready();state.lock().unwrap().playback_failed();
    let (jobs,mut rx,controls,mut cx,cancel)=channels();
    let response=dispatch(serde_json::from_value(json!({"v":7,"command":"status"})).unwrap(),
        &state,&jobs,&controls,&cancel,&Arc::new(Mutex::new(Stats::default())));
    assert_eq!(response["ok"],true);assert_eq!(response["state"]["grant_present"],true);
    assert!(rx.try_recv().is_err()&&cx.try_recv().is_err());
}
#[test]
fn only_explicit_current_selection_admits_failed_playback_retry() {
    let state=ready();{let mut s=state.lock().unwrap();
        s.playback.sink_running=true;s.playback.load_pending=true;s.playback.control_pending=true;
        s.playback_failed();}
    let (jobs,mut rx,controls,_,cancel)=channels();let counts=Arc::new(Mutex::new(Stats::default()));
    state.lock().unwrap().control_queued=true;
    let queued=dispatch(req("select",10),&state,&jobs,&controls,&cancel,&counts);
    assert_eq!(queued["error"],"playback_busy");assert!(rx.try_recv().is_err());
    state.lock().unwrap().control_queued=false;
    let mut invalid=req("select",10);invalid.index=Some(4);
    let absent=dispatch(invalid,&state,&jobs,&controls,&cancel,&counts);
    assert_eq!(absent["error"],"stale_selection");assert!(rx.try_recv().is_err());
    let stale=dispatch(req("select",9),&state,&jobs,&controls,&cancel,&counts);
    assert_eq!(stale["error"],"stale_selection");assert!(rx.try_recv().is_err());
    let retry=dispatch(req("select",10),&state,&jobs,&controls,&cancel,&counts);
    assert_eq!(retry["accepted"],true);assert!(matches!(rx.try_recv(),Ok(Job::Select(_,0))));
    assert_eq!(retry["state"]["playback"]["failed"],true);
    assert_eq!(retry["state"]["playback"]["phase"],"failed");
    for field in ["sink_running","load_pending","control_pending"] {
        assert_eq!(retry["state"]["playback"][field],true,"{field}");
    }
    let again=dispatch(req("select",10),&state,&jobs,&controls,&cancel,&counts);
    assert_eq!(again["error"],"busy");assert!(rx.try_recv().is_err());
}
#[test]
fn failed_resume_does_not_request_helper_or_player() {
    let state=ready();state.lock().unwrap().playback_failed();
    let (jobs,mut rx,controls,mut cx,cancel)=channels();
    let reply=dispatch(req("resume",12),&state,&jobs,&controls,&cancel,&Arc::new(Mutex::new(Stats::default())));
    assert_eq!(reply["error"],"playback_failed");assert!(rx.try_recv().is_err()&&cx.try_recv().is_err());
}

#[test]
fn playback_controls_use_only_the_control_channel() {
    for command in ["pause", "resume", "stop", "logout"] {
        let state = ready();
        state.lock().unwrap().playback.phase = if command == "resume" { "paused" } else { "playing" };
        let (jobs, mut work, controls, mut received, cancel) = channels();
        let counts = Arc::new(Mutex::new(Stats::default()));
        let send = || dispatch(req(command, 12), &state, &jobs, &controls, &cancel, &counts);

        // A full control channel must never send a command through the job queue.
        let slot = controls.try_reserve().unwrap();
        assert_eq!(send()["error"], "busy", "{command}");
        assert!(work.try_recv().is_err());
        assert!(!state.lock().unwrap().control_queued);
        drop(slot);

        // A pending catalog job must not prevent a playback control.
        assert!(jobs.try_send(Job::Search("queued".into())).is_ok());
        {
            let mut s = state.lock().unwrap();
            s.busy = true;
            s.work = WorkKind::Catalog;
        }
        assert_eq!(send()["accepted"], true, "{command}");
        let control = received.try_recv().unwrap();
        let name = match control.kind {
            ControlKind::Pause => "pause",
            ControlKind::Resume => "resume",
            ControlKind::Stop => "stop",
            ControlKind::Logout => "logout",
        };
        assert_eq!((name, control.generation), (command, 12));
        assert!(matches!(work.try_recv(), Ok(Job::Search(query)) if query == "queued"));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn only_current_stop_discards_queued_playback_and_keeps_browsing() {
    for (work, generation, canceled) in [
        (WorkKind::Select, 11, false),
        (WorkKind::Select, 12, true),
        (WorkKind::Seek, 11, false),
        (WorkKind::Catalog, 12, false),
    ] {
        let state = ready();
        let (jobs, mut rx, _, _, _) = channels();
        {
            let mut s = state.lock().unwrap();
            s.busy = true;
            s.control_queued = true;
            s.work = work;
            let job = match work {
                WorkKind::Select => {
                    s.load_queued = true;
                    Job::Select(s.tracks[0].uri.clone(), 0)
                }
                WorkKind::Seek => {
                    s.seek_target = Some((12, 500));
                    Job::Seek
                }
                WorkKind::Catalog => Job::Search("synthetic".into()),
                _ => unreachable!(),
            };
            assert!(jobs.try_send(job).is_ok());
        }
        let (_, stopping) = watch::channel(false);
        let (_, authorization) = watch::channel(None);
        let command = Control { kind: ControlKind::Stop, generation };
        let counts = Arc::new(Mutex::new(Stats::default()));
        assert!(apply_control(command, Some(&mut rx), None, &state,
            &counts, &stopping, &authorization, None).await.is_ok());
        let s = state.lock().unwrap();
        assert!(!s.control_queued && !s.playback.failed);
        assert_eq!(s.busy, !canceled);
        assert_eq!(s.load_queued, work == WorkKind::Select && !canceled);
        assert_eq!(s.seek_target.is_some(), work == WorkKind::Seek);
        assert!(s.work == if canceled { WorkKind::None } else { work });
        assert_eq!(rx.try_recv().is_ok(), !canceled);
    }
}
#[tokio::test(flavor="current_thread")]
async fn stale_consumed_control_releases_queue_without_changing_auth() {
    let state=ready();state.lock().unwrap().control_queued=true;
    let (_,stopping)=watch::channel(false);let (_,authorization)=watch::channel(None);
    assert!(apply_control(Control{kind:ControlKind::Pause,generation:11},None,None,&state,
        &Arc::new(Mutex::new(Stats::default())),&stopping,&authorization,None).await.is_ok());
    let s=state.lock().unwrap();assert!(!s.control_queued);assert!(s.grant_present);
    assert_eq!(s.playback.generation,12);assert_eq!(s.tracks.len(),1);
}
#[tokio::test(flavor="current_thread")]
async fn failed_control_is_contained_with_catalog_intact() {
    let state=ready();state.lock().unwrap().control_queued=true;
    let (_,stopping)=watch::channel(false);let (_,authorization)=watch::channel(None);
    assert!(apply_control(Control{kind:ControlKind::Pause,generation:12},None,None,&state,
        &Arc::new(Mutex::new(Stats::default())),&stopping,&authorization,None).await.is_ok());
    let s=state.lock().unwrap();assert!(s.playback.failed&&s.grant_present);assert!(!s.control_queued);
    assert_eq!(s.tracks.len(),1);assert_eq!(s.generation,10);
}
#[tokio::test(flavor="current_thread")]
async fn stop_cancels_preparation_without_fabricating_playback() {
    let state=ready();{let mut s=state.lock().unwrap();s.playback_failed();s.work=WorkKind::Select;s.control_queued=true;}
    let (tx,mut rx)=mpsc::channel(1);assert!(tx.send(Control{kind:ControlKind::Stop,generation:12}).await.is_ok());
    let (_stop,stopping)=watch::channel(false);let (_auth,authorization)=watch::channel(None);
    let result=during(std::future::pending::<Result<()>>(),true,None,&state,
        &Arc::new(Mutex::new(Stats::default())),&mut rx,&stopping,&authorization,None).await;
    assert!(matches!(result,Ok(Operation::Stopped)));
    assert!(state.lock().unwrap().playback.failed);assert!(state.lock().unwrap().grant_present);
}

#[test]
fn failure_does_not_release_an_unconsumed_control_slot() {
    let state=ready();let mut s=state.lock().unwrap();s.control_queued=true;
    s.playback_failed();assert!(s.control_queued);assert!(s.grant_present);
}

#[test]
fn failure_preserves_last_known_live_output_and_pending_flags() {
    let state=ready();{let mut s=state.lock().unwrap();
        s.playback.sink_running=true;s.playback.load_pending=true;s.playback.control_pending=true;
        s.playback_failed();s.refresh();assert!(s.playback.failed);
        assert!(s.playback.sink_running&&s.playback.load_pending&&s.playback.control_pending);
        assert!(!s.control_queued);}
    let (jobs,mut rx,controls,mut cx,cancel)=channels();
    let reply=dispatch(serde_json::from_value(json!({"v":7,"command":"status"})).unwrap(),
        &state,&jobs,&controls,&cancel,&Arc::new(Mutex::new(Stats::default())));
    assert_eq!(reply["state"]["playback"]["phase"],"failed");
    for field in ["sink_running","load_pending","control_pending"] {
        assert_eq!(reply["state"]["playback"][field],true,"{field}");
    }
    assert!(rx.try_recv().is_err()&&cx.try_recv().is_err());
}
