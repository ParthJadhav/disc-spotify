use super::*;
fn state()->State{
    let mut s=State::new("a".repeat(32),20);s.queue.enabled=true;s.busy=false;s.work=WorkKind::None;
    s.grant_present=true;s.playback_enabled=true;s.playback.generation=10;s.playback.phase="stopped";
    s.query="synthetic query".into();s.tracks_mut().push(Row{art:Default::default(),uri:"spotify:track:0000000000000000000001".into(),title:"Synthetic title".into(),artist:"Synthetic artist".into(),duration_ms:Some(1000)});
    seed(&mut s,0,None,None).ok().unwrap();s
}
fn req(command:&str,generation:u64)->Request{serde_json::from_value(json!({"v":7,"command":command,"instance_id":"a".repeat(32),"generation":generation})).unwrap()}
fn read()->Request{serde_json::from_value(json!({"v":7,"command":"queue_status"})).unwrap()}
#[test]
fn spotify_queue_current_metadata_survives_catalog_navigation(){let mut s=state();let before=reply(&read(),&s)["queue"]["current"].clone();s.clear();s.query="another query".into();assert_eq!(reply(&read(),&s)["queue"]["current"],before);assert!(s.tracks.is_empty());}
#[test]
fn spotify_queue_read_has_instance_and_no_uri_or_account(){let s=state();let value=reply(&read(),&s);assert_eq!(value["queue"]["instance_id"],"a".repeat(32));assert_eq!(value["queue"].as_object().unwrap().len(),16);assert_eq!(value["queue"]["current"].as_object().unwrap().len(),3);assert!(!value.to_string().contains("spotify:track"));}
#[test]
fn spotify_queue_next_checks_generation_instance_and_one_pending_owner(){let mut s=state();let(tx,mut rx)=mpsc::channel(1);assert_eq!(admit(&req("next",9),&mut s,&tx),Err("stale_playback"));let mut wrong=req("next",10);wrong.instance_id=Some("b".repeat(32));assert_eq!(admit(&wrong,&mut s,&tx),Err("stale_instance"));assert_eq!(admit(&req("next",10),&mut s,&tx),Ok(true));assert!(matches!(rx.try_recv(),Ok(Job::QueueStep(_))));assert_eq!(admit(&req("next",10),&mut s,&tx),Err("busy"));}
#[test]
fn spotify_queue_provider_failure_keeps_auth_catalog_and_truthful_output(){let shared=Arc::new(Mutex::new(state()));let before=serde_json::to_value(&*shared.lock().unwrap()).unwrap();let result=Err(Failure::new("queue_radio",7));finish(&shared,&result);let s=shared.lock().unwrap();let after=serde_json::to_value(&*s).unwrap();for key in ["tracks","generation","grant_present","query","playback"]{assert_eq!(before[key],after[key]);}assert_eq!(s.queue.error,Some("radio_unavailable"));assert!(!s.queue.owner.as_ref().unwrap().model.view().auto_enabled);}
#[test]
fn spotify_queue_failure_preserves_sink_and_pending_ownership(){let mut s=state();s.playback.sink_running=true;s.playback.control_pending=true;s.playback.load_pending=true;s.playback_failed();assert!(s.playback.sink_running&&s.playback.control_pending&&s.playback.load_pending);assert!(s.queue.owner.as_ref().unwrap().model.view().failed);let(tx,_)=mpsc::channel(1);assert!(admit(&req("next",10),&mut s,&tx).is_err());}
#[test]
fn spotify_queue_capability_is_conditional_and_merges_art(){for enabled in [false,true]{let mut s=state();s.queue.enabled=enabled;s.artwork=catalog::artwork::Engine::new(true);let shared=Arc::new(Mutex::new(s));let(tx,_)=mpsc::channel(1);let(cx,_)=mpsc::channel(1);let(cancel,_)=watch::channel(None);let info=dispatch(serde_json::from_value(json!({"v":7,"command":"info"})).unwrap(),&shared,&tx,&cx,&cancel,&Arc::new(Mutex::new(Stats::default())));assert_eq!(info["info"]["capabilities"]["art"],1);assert_eq!(info["info"]["capabilities"].get("queue").is_some(),enabled);}}
#[tokio::test(flavor="current_thread")]
async fn spotify_queue_priority_stop_drops_held_fetch_and_disarms(){let shared=Arc::new(Mutex::new(state()));{let mut s=shared.lock().unwrap();s.work=WorkKind::Select;s.control_queued=true;}let(tx,mut rx)=mpsc::channel(1);tx.send(Control{kind:ControlKind::Stop,generation:10}).await.ok().unwrap();let(_stop,stop)=watch::channel(false);let(_cancel,cancel)=watch::channel(None);let result=during(std::future::pending::<Result<()>>(),true,None,&shared,&Arc::new(Mutex::new(Stats::default())),&mut rx,&stop,&cancel,None).await;assert!(matches!(result,Ok(Operation::Stopped)));let s=shared.lock().unwrap();assert!(!s.queue.owner.as_ref().unwrap().model.view().auto_enabled);assert!(s.grant_present&&!s.control_queued);}
#[test]
fn refused_select_preserves_queue_and_resume_intent() {
    let mut s = state();
    s.playback.phase = "playing";
    s.playback.sink_running = true;
    s.refresh();
    assert!(s.last_active.is_some());
    let shared = Arc::new(Mutex::new(s));
    let (jobs, mut rx) = mpsc::channel(1);
    let (controls, _controls) = mpsc::channel(1);
    let (cancel, _cancel) = watch::channel(None);
    let counts = Arc::new(Mutex::new(Stats::default()));
    let select = || {
        let request = serde_json::from_value(json!({"v":8,"command":"select","generation":20,"index":0})).unwrap();
        dispatch(request, &shared, &jobs, &controls, &cancel, &counts)
    };
    let slot = jobs.try_reserve().unwrap();
    let refused = select();
    assert_eq!(refused["error"], "busy");
    assert_eq!(refused["accepted"], false);
    {
        let s = shared.lock().unwrap();
        assert!(!s.queue.selected());
        assert!(s.last_active.is_some());
        assert!(!s.load_queued && !s.busy);
    }
    drop(slot);
    assert_eq!(select()["accepted"], true);
    assert!(matches!(rx.try_recv(), Ok(Job::Select(_, 0))));
    let s = shared.lock().unwrap();
    assert!(s.queue.selected() && s.last_active.is_none());
    assert!(s.load_queued && s.busy);
}
#[test]
fn spotify_queue_legacy_select_allows_playing_only_when_enabled(){for enabled in [false,true]{let mut s=state();s.queue.enabled=enabled;s.playback.phase="playing";s.playback.sink_running=true;let shared=Arc::new(Mutex::new(s));let(tx,mut rx)=mpsc::channel(1);let(cx,_)=mpsc::channel(1);let(cancel,_)=watch::channel(None);let request=serde_json::from_value(json!({"v":7,"command":"select","generation":20,"index":0})).unwrap();let reply=dispatch(request,&shared,&tx,&cx,&cancel,&Arc::new(Mutex::new(Stats::default())));assert_eq!(reply["accepted"],enabled);assert_eq!(rx.try_recv().is_ok(),enabled);}}

#[test]
fn spotify_queue_failed_retry_rearms_art_for_fresh_generation_and_normal_select() {
    use librespot_protocol::metadata::{Image,ImageGroup,image::Size};
    let mut s=state();s.artwork=catalog::artwork::Engine::new(true);
    s.tracks_mut()[0].art=catalog::artwork::ImagePair::from_group(Some(&ImageGroup{image:vec![Image{file_id:Some(vec![1;20]),size:Some(protobuf::EnumOrUnknown::new(Size::SMALL)),..Default::default()}],..Default::default()}));
    let pair=s.tracks[0].art;
    s.artwork.selected(pair,10);
    assert!(s.artwork.manifest(20,&[],Default::default(),10,false,true)["now"].is_null());
    rearm_selection_art(&mut s,0,12).ok().unwrap();
    assert!(s.artwork.manifest(20,&[],Default::default(),12,false,false)["now"].is_null());
    let recovered=s.artwork.manifest(20,&[],Default::default(),13,true,false);
    assert!(!recovered["now"].is_null());assert_eq!(recovered["now"]["playback_generation"],13);
    rearm_selection_art(&mut s,0,13).ok().unwrap();
    assert!(!s.artwork.manifest(20,&[],Default::default(),14,true,false)["now"].is_null());
}

#[test]
fn unavailable_giveup_is_queue_error_without_playback_failure_or_completion() {
    let shared=Arc::new(Mutex::new(state()));
    {let mut s=shared.lock().unwrap();s.queue.skipped=5;}
    let before=shared.lock().unwrap().playback;
    finish(&shared,&Err(Failure::new("track_unavailable",14)));
    let mut s=shared.lock().unwrap();
    assert_eq!(reply(&read(),&s)["queue"]["skipped"],5);
    assert_eq!(s.queue.error,Some("track_unavailable"));
    assert_eq!(serde_json::to_value(s.playback).unwrap(),serde_json::to_value(before).unwrap());
    assert!(!s.queue.owner.as_ref().unwrap().model.view().auto_enabled);
    s.queue.user_action();
    assert_eq!(s.queue.skipped,0);assert_eq!(s.queue.error,None);
}

#[test]
fn actor_skips_at_most_five_and_never_changes_playback_generation() {
    for direction in [model::Direction::Next,model::Direction::Previous] {
        let mut s=state();
        let items=(1..=8).map(|n|format!("spotify:track:{n:022}")).collect();
        let selected=if direction==model::Direction::Next{0}else{7};
        let owner=s.queue.owner.as_mut().unwrap();
        owner.model=model::Queue::new(1,model::Kind::Liked,items,selected,false,10).unwrap();
        let fence=owner.model.manual(direction,playback(s.playback)).unwrap();
        let mut next=owner.model.clone();let mut pending=fence;let mut consecutive=0;
        let shared=Arc::new(Mutex::new(s));
        let context=shared.lock().unwrap().queue.owner.as_ref().unwrap().context.clone();
        for expected in 1..=5 {
            let result=skip_unavailable(&shared,fence,&mut next,pending,&mut consecutive,&context);
            assert_eq!(shared.lock().unwrap().queue.skipped,expected);
            assert_eq!(shared.lock().unwrap().playback.generation,10);
            assert_eq!(next.view().playback_generation,10);
            if expected<5 {pending=result.ok().unwrap();}
            else {assert_eq!(result.err().unwrap().phase,"track_unavailable");}
        }
        assert_eq!(consecutive,5);
        // Disarming the external reservation prevents a late skip or commit.
        shared.lock().unwrap().queue.disarm();
        assert_eq!(skip_unavailable(&shared,fence,&mut next,pending,&mut 0,&context).err().unwrap().phase,"queue_stale");
        assert_eq!(shared.lock().unwrap().queue.skipped,5);
    }
}
#[test]
fn user_next_resets_count_but_reads_and_refused_actions_keep_it() {
    let mut s=state();s.queue.skipped=3;
    let(tx,_rx)=mpsc::channel(1);assert_eq!(admit(&req("next",10),&mut s,&tx),Ok(true));
    assert_eq!(s.queue.skipped,0);
    // A read and a refused stale action preserve the count.
    s.queue.skipped=2;let _=reply(&read(),&s);
    assert_eq!(admit(&req("next",9),&mut s,&tx),Err("stale_playback"));
    assert_eq!(s.queue.skipped,2);
}

#[test]
fn wifi_restore_keeps_queue_window_context_metadata_and_settings() {
    let mut s=state();s.query.clear();
    let first=s.tracks[0].clone();
    for id in [2,3] {let mut row=first.clone();row.uri=format!("spotify:track:{id:022}");s.tracks_mut().push(row);}
    s.playback.phase="paused";seed(&mut s,1,None,None).ok().unwrap();
    let observed=playback(s.playback);
    s.queue.owner.as_mut().unwrap().model.settings(observed,Some(true),Some(model::Repeat::Context)).unwrap();
    let mut saved=s.queue.clone();let before=saved.owner.as_ref().unwrap();
    let current=before.model.current().to_owned();let window=before.model.retained().map(str::to_owned).collect::<Vec<_>>();
    let context=before.context.row(&current).unwrap();
    restored(&mut saved,12).ok().unwrap();let owner=saved.owner.as_ref().unwrap();let view=owner.model.view();
    assert_eq!(owner.model.current(),current);assert_eq!(owner.model.retained().collect::<Vec<_>>(),window);
    assert_eq!(owner.context.row(&current).unwrap().title,context.title);
    assert_eq!(view.kind,model::Kind::Liked);assert_eq!(view.playback_generation,12);
    assert!(view.shuffle&&view.auto_enabled&&view.can_next&&view.can_previous);assert_eq!(view.repeat,model::Repeat::Context);
}

#[test]
fn scratch_refusal_keeps_current_row_and_never_increments_skips() {
    let shared=Arc::new(Mutex::new(state()));
    let before=reply(&read(),&shared.lock().unwrap())["queue"]["current"].clone();
    finish(&shared,&Err(Failure::new("scratch_memory",14)));
    let s=shared.lock().unwrap();
    assert_eq!(s.queue.skipped,0);assert_eq!(s.queue.error,Some("playback_failed"));
    assert!(s.playback.failed);
    assert_eq!(reply(&read(),&s)["queue"]["current"],before);
    assert_ne!(s.queue.error,Some("track_unavailable"));
}

#[tokio::test(flavor="current_thread")]
async fn restored_search_suffix_advances_once_and_keeps_cover_and_membership() {
    use std::{io::{Read,Write},os::unix::{net::UnixListener,fs::{DirBuilderExt,PermissionsExt}}};
    let dir=std::env::temp_dir().join(format!("disc-restored-end-{}",std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let path=dir.join("helper.sock");let listener=UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
    let peer=std::thread::spawn(move || {
        let (mut stream,_)=listener.accept().unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let mut data=0;
        loop {
            let mut header=[0;12];stream.read_exact(&mut header).unwrap();
            let length=u32::from_le_bytes(header[8..].try_into().unwrap()) as usize;
            assert!(length<=4096);
            assert_eq!(header,crate::audio_transport::header(header[5],length));
            let mut body=vec![0;length];stream.read_exact(&mut body).unwrap();
            if header[5]==crate::audio_transport::DATA {data+=1;}
            stream.write_all(&crate::audio_transport::header(header[5]|0x80,0)).unwrap();
            if header[5]==crate::audio_transport::STOP {assert!(data>0);break;}
        }
    });
    let session=librespot_core::Session::new(librespot_core::config::SessionConfig::default(),None);
    let mut player=ResidentPlayer::new_helper_fixture(session.clone(),path.clone()).ok().unwrap();
    let mut cancel:Cancellation=Box::pin(std::future::pending());
    // Establish a real preceding generation without starting the helper stream.
    player.enqueue_strict_ogg_fixture_inner(crate::strict_ogg_fixtures::raw_encoded(),None,false,0,true).ok().unwrap().await.unwrap().unwrap();
    player.wait_restore(true,&mut cancel).await.ok().unwrap();
    player.stop(&mut cancel).await.ok().unwrap();
    let loaded=player.enqueue_strict_ogg_fixture_inner(crate::strict_ogg_fixtures::raw_encoded(),None,false,2900,true).ok().unwrap();
    loaded.await.unwrap().unwrap();
    player.wait_restore(true,&mut cancel).await.ok().unwrap();
    let generation=player.handle().snapshot().ok().unwrap().generation;
    let mut s=state();s.playback.generation=generation-1;s.playback.phase="paused";
    s.tracks_mut()[0].uri=crate::playback::TRACK.into();
    s.artwork=catalog::artwork::Engine::new(true);
    use librespot_protocol::metadata::{Image,ImageGroup,image::Size};
    s.tracks_mut()[0].art=catalog::artwork::ImagePair::from_group(Some(&ImageGroup{image:vec![Image{file_id:Some(vec![1;20]),size:Some(protobuf::EnumOrUnknown::new(Size::SMALL)),..Default::default()}],..Default::default()}));
    seed(&mut s,0,None,None).ok().unwrap();
    s.queue.owner.as_mut().unwrap().saved=Some(true);
    assert_eq!(s.queue.owner.as_ref().unwrap().model.view().kind,model::Kind::Radio);
    // Browser rows disappear during epoch replacement and can change after search.
    s.clear();s.artwork.reset();
    restored(&mut s.queue,generation).ok().unwrap();
    rearm_restored_art(&mut s,generation-1);
    let art=s.artwork.manifest(21,&[],Default::default(),generation,true,false);
    assert_eq!(art["now"]["playback_generation"],generation);
    assert!(!art["now"].is_null());assert_eq!(reply(&read(),&s)["queue"]["saved"],true);
    s.playback_handle=Some(player.handle());
    player.restore_control(false).ok().unwrap();
    player.wait_restore(false,&mut cancel).await.ok().unwrap();
    tokio::time::timeout(Duration::from_secs(4),async {
        while !player.handle().completion_snapshot().ok().unwrap().terminal_observed {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await.unwrap();
    let completion=player.handle().completion_snapshot().ok().unwrap();
    assert_eq!(completion.reason,"decoder_exhausted");
    assert!(!completion.failed&&completion.sink_stop_ack&&completion.helper_stop_ack);
    let proof=player.handle().structural_snapshot().ok().unwrap().unwrap();
    assert!(!proof.complete_for(proof.play_request_id));
    assert!(proof.exhausted_after_seek_for(proof.play_request_id));
    let shared=Arc::new(Mutex::new(s));
    assert!(natural(&shared,false).is_some());
    assert!(natural(&shared,false).is_none());
    player.close().await.ok().unwrap();session.shutdown();peer.join().unwrap();
    std::fs::remove_file(path).unwrap();std::fs::remove_dir(dir).unwrap();
}
// ---- track boundary inside an outage (session_recovery.rs observe_invalid), through the actor's own paths ----
fn liked(uris:&[String])->State {
    let mut s=state();s.query.clear();s.tracks_mut().clear();
    for (i,uri) in uris.iter().enumerate() {s.tracks_mut().push(Row{art:Default::default(),uri:uri.clone(),title:format!("Synthetic {i}"),artist:"Synthetic".into(),duration_ms:Some(1000+i as u32)});}
    seed(&mut s,0,None,None).ok().unwrap();assert_eq!(s.queue.owner.as_ref().unwrap().model.view().kind,model::Kind::Liked);s
}
// The AP session is seen invalid: the recovery context decides what the replacement epoch restores.
fn lose_session(shared:&Shared)->super::super::epoch_recovery::Context {
    let (_global_tx,global)=watch::channel(false);let (local,_)=watch::channel(false);
    let c=super::super::epoch_recovery::Context::new(None,Duration::from_millis(1),None,global,local);
    let session=librespot_core::Session::new(librespot_core::config::SessionConfig::default(),None);session.shutdown();
    shared.lock().unwrap().active_session=Some(session);
    assert!(c.observe_invalid(shared));c
}
fn uri(n:u32)->String {format!("spotify:track:{n:022}")}
#[tokio::test(flavor="current_thread")]
async fn outage_boundary_skips_an_unavailable_next_track_and_keeps_the_track_end() {
    let (a,b,c,d)=(uri(1),uri(2),uri(3),uri(4));
    let mut s=liked(&[a.clone(),b.clone(),c.clone(),d.clone()]);
    let completion=model::Completion{generation:10,exhausted:true,terminal:true,failed:false,sink_ack:true,helper_ack:true,samples:100};
    // A ends; the actor reserves its natural step (natural() -> reserve_natural), remembering A->B
    let ticket=reserve_natural(&mut s,completion).unwrap();
    s.queue.age_boundary(session_recovery_auto_play()+Duration::from_secs(1));
    let (mut next,context)={let o=s.queue.owner.as_ref().unwrap();(o.model.clone(),o.context.clone())};
    let shared=Arc::new(Mutex::new(s));
    // run(): B is unavailable at preflight, so the step skips locally to C ...
    let pending=skip_unavailable(&shared,ticket,&mut next,ticket,&mut 0,&context).ok().unwrap();
    assert_eq!(next.target(pending).unwrap(),Some(c.as_str()));
    // ... and preparing C fails on the network (the outage); the AP loss is seen afterwards
    finish(&shared,&Err(Failure::new("audio_key",14)));
    let recovery=lose_session(&shared);
    let mut resume=recovery.resume.lock().unwrap();let saved=resume.saved.as_mut().unwrap();
    assert_eq!(resume_uri(&saved.queue),Some(c.as_str()),"recovery continues with C, not the unavailable B");
    assert_eq!((saved.view.position_ms,saved.view.duration_ms),(0,Some(1002)));
    assert_eq!(saved.ready_phase(),"paused","the Play window still runs from A's end");
    restored(&mut saved.queue,11).ok().unwrap();
    drop(resume);
    // a skip that runs off the cached window cannot continue offline: failed, not idle and not B
    let mut s=liked(&[a.clone(),b.clone()]);let ticket=reserve_natural(&mut s,completion).unwrap();
    let (mut next,context)={let o=s.queue.owner.as_ref().unwrap();(o.model.clone(),o.context.clone())};
    let shared=Arc::new(Mutex::new(s));
    let error=skip_unavailable(&shared,ticket,&mut next,ticket,&mut 0,&context).err().unwrap();
    finish(&shared,&Err(error));
    let recovery=lose_session(&shared);assert!(!recovery.resume_pending());assert!(recovery.resume.lock().unwrap().failed.is_none());
}
fn session_recovery_auto_play()->Duration {super::super::epoch_recovery::AUTO_PLAY_LIMIT}
#[tokio::test(flavor="current_thread")]
async fn outage_recovery_never_overrides_an_accepted_select() {
    use std::{io::{Read,Write},os::unix::{net::UnixListener,fs::{DirBuilderExt,PermissionsExt}}};
    let dir=std::env::temp_dir().join(format!("disc-select-fence-{}",std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let path=dir.join("helper.sock");let listener=UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
    let peer=std::thread::spawn(move || {
        let (mut stream,_)=listener.accept().unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        loop {
            let mut header=[0;12];stream.read_exact(&mut header).unwrap();
            let length=u32::from_le_bytes(header[8..].try_into().unwrap()) as usize;
            let mut body=vec![0;length];stream.read_exact(&mut body).unwrap();
            stream.write_all(&crate::audio_transport::header(header[5]|0x80,0)).unwrap();
            if header[5]==crate::audio_transport::STOP {break;}
        }
    });
    // A real Player whose track A ends naturally (decoder exhausted, sink and helper stopped)
    let session=librespot_core::Session::new(librespot_core::config::SessionConfig::default(),None);
    let mut player=ResidentPlayer::new_helper_fixture(session.clone(),path.clone()).ok().unwrap();
    let mut cancel:Cancellation=Box::pin(std::future::pending());
    player.enqueue_strict_ogg_fixture_inner(crate::strict_ogg_fixtures::raw_encoded(),None,false,0,true).ok().unwrap().await.unwrap().unwrap();
    player.wait_restore(true,&mut cancel).await.ok().unwrap();
    player.stop(&mut cancel).await.ok().unwrap();
    player.enqueue_strict_ogg_fixture_inner(crate::strict_ogg_fixtures::raw_encoded(),None,false,2900,true).ok().unwrap().await.unwrap().unwrap();
    player.wait_restore(true,&mut cancel).await.ok().unwrap();
    player.restore_control(false).ok().unwrap();player.wait_restore(false,&mut cancel).await.ok().unwrap();
    tokio::time::timeout(Duration::from_secs(4),async {
        while !player.handle().completion_snapshot().ok().unwrap().terminal_observed {tokio::time::sleep(Duration::from_millis(5)).await;}
    }).await.unwrap();
    let generation=player.handle().snapshot().ok().unwrap().generation;
    let (a,b,x)=(crate::playback::TRACK.to_owned(),uri(2),uri(3));
    let ended=|| {let mut s=liked(&[a.clone(),b.clone(),x.clone()]);s.playback_handle=Some(player.handle());
        // bind the queue to the Player's generation; no natural step has consumed its completion
        s.playback.generation=generation;s.queue.owner.as_mut().unwrap().model=model::Queue::new(9,model::Kind::Liked,vec![a.clone(),b.clone(),x.clone()],0,false,generation).unwrap();
        s.refresh();assert_eq!(s.playback.phase,"stopped");assert!(!s.queue.has_boundary());Arc::new(Mutex::new(s))};
    // control: the session drops right after A ended, before the natural step ran -> B from 0
    let shared=ended();let recovery=lose_session(&shared);
    assert_eq!(resume_uri(&recovery.resume.lock().unwrap().saved.as_ref().unwrap().queue),Some(b.as_str()));
    // the user selects X (actual admission) before progression reserves a ticket; the session drops during X's preflight
    for drop_after in ["admission","failed_select"] {
        let shared=ended();
        let(jobs,mut queued)=mpsc::channel(1);let(controls,_)=mpsc::channel(1);let(cancel_tx,_)=watch::channel(None);
        let generation=shared.lock().unwrap().generation;
        let reply=dispatch(serde_json::from_value(json!({"v":7,"command":"select","generation":generation,"index":2})).unwrap(),&shared,&jobs,&controls,&cancel_tx,&Arc::new(Mutex::new(Stats::default())));
        assert_eq!(reply["accepted"],true,"{reply}");assert!(matches!(queued.try_recv(),Ok(Job::Select(uri,2)) if uri==x));
        if drop_after=="failed_select" {
            // X's preflight refused it (no Player state changed) and the Select job settled
            let mut s=shared.lock().unwrap();s.load_queued=false;s.work=WorkKind::None;s.busy=false;
        }
        let recovery=lose_session(&shared);
        assert!(!recovery.resume_pending(),"{drop_after}: recovery must not play B over the selected X");
        // the selection could not continue in another session: failed playback, never A's queue
        assert!(recovery.resume.lock().unwrap().failed.is_some_and(|v|v.failed),"{drop_after}");
        // nor does the live actor record a boundary for the old queue afterwards
        let mut s=shared.lock().unwrap();s.load_queued=false;s.work=WorkKind::None;s.busy=false;s.mutations_closed=false;
        let completion=completion(&player.handle().completion_snapshot().ok().unwrap());
        s.playback=player.handle().snapshot().ok().unwrap();
        let _=reserve_natural(&mut s,completion);assert!(!s.queue.has_boundary(),"{drop_after}");
    }
    player.close().await.ok().unwrap();session.shutdown();peer.join().unwrap();
    std::fs::remove_file(path).unwrap();std::fs::remove_dir(dir).unwrap();
}

// Review round 2: Select X, Stop before it loads, Next starts B on the old queue; B then ends inside an outage.
#[tokio::test(flavor="current_thread")]
async fn outage_after_select_stop_next_continues_the_queue() {
    let (a,b,c,x)=(uri(1),uri(2),uri(3),uri(9));
    let mut s=liked(&[a.clone(),b.clone(),c.clone()]);
    s.playback.phase="playing";s.playback.sink_running=true;
    s.tracks_mut().push(Row{art:Default::default(),uri:x.clone(),title:"X".into(),artist:"Synthetic".into(),duration_ms:Some(1009)});
    let shared=Arc::new(Mutex::new(s));
    let(jobs,mut queued)=mpsc::channel(1);let(controls,mut stops)=mpsc::channel(1);let(cancel_tx,_)=watch::channel(None);
    let stats=Arc::new(Mutex::new(Stats::default()));
    let send=|shared:&Shared,value:Value|dispatch(serde_json::from_value(value).unwrap(),shared,&jobs,&controls,&cancel_tx,&stats);
    let generation=shared.lock().unwrap().generation;
    assert_eq!(send(&shared,json!({"v":7,"command":"select","generation":generation,"index":3}))["accepted"],true);
    assert!(matches!(queued.try_recv(),Ok(Job::Select(uri,3)) if uri==x));assert!(shared.lock().unwrap().queue.selected());
    // Stop before X loads: the fenced Stop control, applied by apply_control (disarm) as the Select job ends Stopped
    assert_eq!(send(&shared,json!({"v":7,"command":"stop","instance_id":"a".repeat(32),"generation":10}))["accepted"],true);
    assert!(matches!(stops.try_recv(),Ok(Control{kind:ControlKind::Stop,..})));
    {let mut s=shared.lock().unwrap();s.queue.disarm();s.control_queued=false;s.busy=false;s.load_queued=false;s.work=WorkKind::None;
        s.playback.phase="stopped";s.playback.sink_running=false;}
    // Next on the old queue: actual admission, then run()'s commit of the started B
    assert_eq!(send(&shared,json!({"v":7,"command":"next","instance_id":"a".repeat(32),"generation":10}))["accepted"],true);
    let Ok(Job::QueueStep(ticket))=queued.try_recv() else {panic!("no queue step")};
    {let mut s=shared.lock().unwrap();
        let (mut next,context)={let o=s.queue.owner.as_ref().unwrap();(o.model.clone(),o.context.clone())};
        next.started(ticket,11).unwrap();let row=context.row(&b).unwrap();
        let observed=PlaybackView{phase:"playing",generation:11,sink_running:true,pcm_samples:48_000,..Default::default()};
        committed(&mut s,ticket,next,context,row,None,observed,10).ok().unwrap();
        assert!(!s.queue.selected()&&!s.queue.has_boundary());
        s.busy=false;s.load_queued=false;s.work=WorkKind::None;
        // B ends from the spool inside the outage; its natural step is reserved and fails on the network
        s.playback=PlaybackView{phase:"stopped",generation:11,..Default::default()};
        assert!(reserve_natural(&mut s,model::Completion{generation:11,exhausted:true,terminal:true,failed:false,sink_ack:true,helper_ack:true,samples:100}).is_some());
        assert!(s.queue.has_boundary());}
    finish(&shared,&Err(Failure::new("audio_key",14)));
    let recovery=lose_session(&shared);
    assert_eq!(resume_uri(&recovery.resume.lock().unwrap().saved.as_ref().unwrap().queue),Some(c.as_str()),"C follows B after the outage");
    // a manual step's own target is what an outage during its load restores (not the track it left)
    let shared=Arc::new(Mutex::new({let mut s=liked(&[a.clone(),b.clone(),c.clone()]);s.playback.phase="playing";s.playback.sink_running=true;s}));
    shared.lock().unwrap().refresh();assert!(shared.lock().unwrap().last_active.is_some());
    assert_eq!(send(&shared,json!({"v":7,"command":"next","instance_id":"a".repeat(32),"generation":10}))["accepted"],true);
    let _=queued.try_recv();assert!(shared.lock().unwrap().last_active.is_none());
    finish(&shared,&Err(Failure::new("metadata",14)));
    let recovery=lose_session(&shared);
    let resume=recovery.resume.lock().unwrap();let saved=resume.saved.as_ref().unwrap();
    assert_eq!((resume_uri(&saved.queue),saved.view.position_ms),(Some(b.as_str()),0));
}
// Review round 3: a filtered Liked Songs queue at the end of its 20-row block; the next block comes from the
// scan held in memory (no provider request) and the resolved track's preparation fails on the network.
#[tokio::test(flavor="current_thread")]
async fn outage_after_a_supplied_page_restores_the_resolved_track() {
    let rows=std::sync::Arc::new((1..=25).map(|n|catalog::CatalogRow{art:Default::default(),uri:uri(n),title:format!("Liked {n}"),artist:"Synthetic".into(),duration_ms:Some(1000+n)}).collect::<Vec<_>>());
    let (context,items,chosen)=QueueContext::filtered_liked(rows,catalog::paging::Pager::terminal_fixture(),19).ok().unwrap();
    assert!(context.more());
    let mut s=state();
    let current=context.row(&uri(20)).unwrap().into();
    s.queue.owner=Some(Owner{model:model::Queue::new(9,model::Kind::Liked,items,chosen,true,10).unwrap(),context,current,saved:None});
    let completion=model::Completion{generation:10,exhausted:true,terminal:true,failed:false,sink_ack:true,helper_ack:true,samples:100};
    // track 20 ends; its natural step needs the next block
    let ticket=reserve_natural(&mut s,completion).unwrap();assert_eq!(ticket.target,model::Target::FetchNext);
    s.queue.age_boundary(super::super::epoch_recovery::AUTO_PLAY_LIMIT+Duration::from_secs(1));
    let (mut next,mut context)={let o=s.queue.owner.as_ref().unwrap();(o.model.clone(),o.context.clone())};
    let shared=Arc::new(Mutex::new(s));
    // run(): the block is supplied from memory (the session is never used) ...
    let session=librespot_core::Session::new(librespot_core::config::SessionConfig::default(),None);
    let mut cancel:Cancellation=Box::pin(std::future::pending());
    supply(&shared,&mut next,&mut context,ticket,&session,&mut FetchBudget::new(),&mut cancel).await.ok().unwrap();
    assert_eq!(next.target(ticket).unwrap(),Some(uri(21).as_str()));
    // ... and preparing track 21 fails on the network; then the AP loss is seen
    finish(&shared,&Err(Failure::new("audio_key",14)));
    let recovery=lose_session(&shared);
    let mut resume=recovery.resume.lock().unwrap();let saved=resume.saved.as_mut().unwrap();
    assert_eq!(resume_uri(&saved.queue),Some(uri(21).as_str()),"the resolved track, not failed playback");
    assert_eq!((saved.view.position_ms,saved.view.duration_ms),(0,Some(1021)));
    assert_eq!(saved.ready_phase(),"paused","the Play window still runs from track 20's end");
    restored(&mut saved.queue,11).ok().unwrap();
    assert!(resume.failed.is_none());
    session.shutdown();
}


#[test]
fn queue_radio_only_seeds_selected_search_result() {
    let mut s = state();
    for n in 2..=20 {
        let mut row = s.tracks[0].clone();
        row.uri = format!("spotify:track:{n:022}");
        row.title = format!("Synthetic {n}");
        s.tracks_mut().push(row);
    }
    seed(&mut s, 12, None, None).ok().unwrap();
    let owner = s.queue.owner.as_ref().unwrap();
    assert_eq!(owner.model.view().kind, model::Kind::Radio);
    assert_eq!(owner.model.view().retained, 1);
    assert_eq!(owner.model.current(), s.tracks[12].uri);
    assert_eq!(owner.context.row(owner.model.current()).unwrap().title, "Synthetic 13");
    assert!(owner.context.row(&s.tracks[11].uri).is_none());
    assert!(owner.context.row(&s.tracks[13].uri).is_none());
}
