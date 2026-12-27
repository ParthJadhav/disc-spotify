//! v8.3 playback-scoped admission; no catalog or helper ownership changes.
use super::*;
fn identity(request:&Request,state:&State)->std::result::Result<(),&'static str> {
    request.validate()?;
    if request.instance_id.as_deref()!=Some(state.instance.as_str()){return Err("stale_instance");}
    if request.generation!=Some(state.playback.generation){return Err("stale_playback");}
    if state.mutations_closed||!state.grant_present||!state.playback_enabled {return Err("playback_unqualified");}
    if state.playback.failed||!matches!(state.playback.phase,"playing"|"paused"){return Err("playback_state");}
    if state.playback.load_pending||state.load_queued||state.control_queued {return Err("busy");}
    Ok(())
}
pub fn lyrics_reply(request:&Request,state:&mut State)->Value {
    let result=(|| {
        identity(request,state)?;
        let session=state.active_session.clone().filter(|s|!s.is_invalid()).ok_or("lyrics_unavailable")?;
        let uri=state.playback_handle.as_ref().ok_or("lyrics_unavailable")?.current_track().map_err(|_|"lyrics_unavailable")?;
        if uri.is_empty(){return Err("lyrics_unavailable");}
        Ok(state.lyrics.read(session,&uri,&state.instance,state.playback.generation,request.offset.unwrap() as usize))
    })();
    json!({"v":8,"ok":result.is_ok(),"accepted":false,"error":result.as_ref().err(),"lyrics":result.ok()})
}
pub fn admit_seek(request:&Request,state:&mut State,jobs:&mpsc::Sender<Job>)->std::result::Result<bool,&'static str> {
    identity(request,state)?;
    if state.busy && state.work!=WorkKind::Seek {return Err("busy");}
    if state.playback.control_pending && state.work!=WorkKind::Seek {return Err("busy");}
    let duration=state.playback.duration_ms.ok_or("duration_unavailable")?;
    if duration==0{return Err("duration_unavailable");}
    let target=request.position_ms.unwrap().min(duration-1);
    if state.work!=WorkKind::Seek {
        jobs.try_send(Job::Seek).map_err(|_|"busy")?;
        state.busy=true;state.work=WorkKind::Seek;state.jobs=state.jobs.saturating_add(1);
    }
    state.seek_target=Some((state.playback.generation,target));
    Ok(true)
}
pub async fn run_seek(player:Option<&ResidentPlayer>,state:&Shared,cancel:&mut Cancellation)->Result<()> {
    let player=player.ok_or_else(||Failure::new("resident_seek",9))?;
    loop {
        // One slot and one worker; bursts replace the pending target before decoder I/O.
        tokio::time::sleep(Duration::from_millis(30)).await;
        let target=state.lock().unwrap_or_else(|e|e.into_inner()).seek_target.take();
        let Some((generation,position))=target else {return Ok(());};
        player.seek(generation,position,cancel).await?;
        let mut status=state.lock().unwrap_or_else(|e|e.into_inner());status.refresh();
        if status.playback.phase=="stopped" {
            // Watchdog recovery does not acknowledge a rebase or advance the queue.
            status.seek_target=None;
            // A successful near-end seek can genuinely exhaust before this
            // worker is polled again. Preserve that already-certified completion.
            if !player.handle().completion_snapshot()?.terminal_observed {status.queue.disarm();}
        }
        if status.seek_target.is_none(){status.busy=false;status.work=WorkKind::None;return Ok(());}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use librespot_core::Session;
    fn request(command:&str)->Value {json!({"v":8,"command":command,"instance_id":"0123456789abcdef0123456789abcdef","generation":3})}
    fn state()->State {let mut s=State::new("0123456789abcdef0123456789abcdef".into(),1);s.grant_present=true;s.playback_enabled=true;s.busy=false;s.work=WorkKind::None;
        s.playback=PlaybackView {phase:"playing",generation:3,duration_ms:Some(1000),..Default::default()};s}
    #[tokio::test(flavor="current_thread")]
    async fn seek_ack_followed_by_real_eof_before_worker_wakes_still_advances_once() {
        use crate::audio_transport as wire;
        use std::{io::{Read,Write},os::unix::{net::UnixListener,fs::{DirBuilderExt,PermissionsExt}}};
        let dir=std::env::temp_dir().join(format!("disc-seek-late-worker-{}",std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let path=dir.join("helper.sock");let listener=UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
        let (flush,flushing)=tokio::sync::oneshot::channel();
        let peer=std::thread::spawn(move || {
            let (mut stream,_)=listener.accept().unwrap();let mut flush=Some(flush);
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            loop {
                let mut header=[0;12];stream.read_exact(&mut header).unwrap();
                let length=u32::from_le_bytes(header[8..].try_into().unwrap()) as usize;
                assert_eq!(header,wire::header(header[5],length));assert!(length<=4096);
                stream.read_exact(&mut vec![0;length]).unwrap();
                if header[5]==wire::FLUSH {
                    flush.take().unwrap().send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(100));
                }
                stream.write_all(&wire::header(header[5]|0x80,0)).unwrap();
                if header[5]==wire::STOP {break;}
            }
        });
        let session=Session::new(Default::default(),None);
        let mut player=ResidentPlayer::new_helper_fixture(session.clone(),path.clone()).ok().unwrap();
        player.enqueue_strict_ogg_fixture_inner(crate::strict_ogg_fixtures::raw_encoded(),None,false,0,true)
            .ok().unwrap().await.unwrap().unwrap();
        let mut cancel:Cancellation=Box::pin(std::future::pending());
        player.resume(&mut cancel).await.ok().unwrap();
        let mut s=state();s.playback_handle=Some(player.handle());s.refresh();s.queue.enabled=true;
        s.tracks_mut().push(Row {art:Default::default(),uri:crate::playback::TRACK.into(),
            title:"Synthetic".into(),artist:"Synthetic".into(),duration_ms:Some(3001)});
        s.tracks_mut().push(Row {art:Default::default(),uri:"spotify:track:0000000000000000000001".into(),
            title:"Next".into(),artist:"Synthetic".into(),duration_ms:Some(3001)});
        queue_actor::seed(&mut s,0,None,None).ok().unwrap();
        let generation=s.playback.generation;
        let shared=Arc::new(Mutex::new(s));let (jobs,mut rx)=mpsc::channel(1);
        let request=serde_json::from_value(json!({"v":8,"command":"seek",
            "instance_id":"0123456789abcdef0123456789abcdef","generation":generation,"position_ms":2900})).unwrap();
        admit_seek(&request,&mut shared.lock().unwrap(),&jobs).unwrap();rx.try_recv().unwrap();
        let mut worker=Box::pin(run_seek(Some(&player),&shared,&mut cancel));
        tokio::select! {
            result=&mut worker=>panic!("seek completed before held FLUSH: {}",result.is_ok()),
            result=flushing=>result.unwrap(),
        }
        // Leave the worker future unpolled while continuing to drive Tokio's
        // timers used by the native player; allow Seeked and real EOF to arrive.
        let end=Instant::now()+Duration::from_secs(4);
        while !player.handle().completion_snapshot().ok().unwrap().terminal_observed {
            assert!(Instant::now()<end,"native suffix did not terminate");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let result=worker.await;
        assert!(result.is_ok());
        assert!(queue_actor::natural(&shared,false).is_some());
        assert!(queue_actor::natural(&shared,false).is_none());
        player.close().await.ok().unwrap();session.shutdown();peer.join().unwrap();
        std::fs::remove_file(path).unwrap();std::fs::remove_dir(dir).unwrap();
    }
    #[tokio::test(flavor="current_thread")]
    async fn rapid_seek_replacement_keeps_latest_target_and_stop_remains_admissible() {
        let session=Session::new(Default::default(),None);
        let mut player=ResidentPlayer::new(session.clone());
        let source=librespot_playback::player::FixtureSeekSource::default();
        player.enqueue_strict_ogg_source_fixture(crate::strict_ogg_fixtures::raw_encoded(),None,false,0,true,Some(source.clone()))
            .ok().unwrap().await.unwrap().unwrap();
        let mut s=state();s.playback_handle=Some(player.handle());s.refresh();
        let generation=s.playback.generation;
        let shared=Arc::new(Mutex::new(s));
        let (jobs,mut jobs_rx)=mpsc::channel(1);
        let seek_request=|position|serde_json::from_value::<Request>(json!({"v":8,"command":"seek",
            "instance_id":"0123456789abcdef0123456789abcdef","generation":generation,"position_ms":position})).unwrap();
        admit_seek(&seek_request(2900),&mut shared.lock().unwrap(),&jobs).unwrap();
        assert!(matches!(jobs_rx.try_recv(),Ok(Job::Seek)));
        source.throttle(60_000);
        let mut cancel:Cancellation=Box::pin(std::future::pending());
        let replace=async {
            let deadline=Instant::now()+Duration::from_secs(2);
            while !player.handle().snapshot().ok().unwrap().control_pending {
                assert!(Instant::now()<deadline);tokio::time::sleep(Duration::from_millis(5)).await;
            }
            for target in [100,1500,500] {
                let mut s=shared.lock().unwrap();s.refresh();
                admit_seek(&seek_request(target),&mut s,&jobs).unwrap();
            }
            assert!(jobs_rx.try_recv().is_err());
            source.throttle(0);
        };
        let (result,())=tokio::join!(run_seek(Some(&player),&shared,&mut cancel),replace);
        assert!(result.is_ok());
        let view=player.handle().snapshot().ok().unwrap();
        assert!(view.position_ms.abs_diff(500)<100&&!view.failed&&!view.control_pending);
        assert!(!shared.lock().unwrap().busy);

        // Drive the real worker's during() path: Stop must drop the seek future,
        // wake its source, clear pending state and receive a genuine Stop ACK.
        admit_seek(&seek_request(2900),&mut shared.lock().unwrap(),&jobs).unwrap();
        assert!(matches!(jobs_rx.try_recv(),Ok(Job::Seek)));
        source.throttle(60_000);
        let (controls,mut controls_rx)=mpsc::channel(1);
        let (stopping_tx,stopping)=watch::channel(false);
        let (auth,auth_rx)=watch::channel(None);
        let counts=Arc::new(Mutex::new(Stats::default()));
        let stop=async {
            let deadline=Instant::now()+Duration::from_secs(2);
            while !player.handle().snapshot().ok().unwrap().control_pending {
                assert!(Instant::now()<deadline);tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let r=serde_json::from_value(json!({"v":8,"command":"stop",
                "instance_id":"0123456789abcdef0123456789abcdef","generation":generation})).unwrap();
            let reply=dispatch(r,&shared,&jobs,&controls,&auth,&counts);
            assert_eq!(reply["accepted"],true,"{reply}");
        };
        let (result,())=tokio::join!(during(run_seek(Some(&player),&shared,&mut cancel),true,Some(&player),
            &shared,&counts,&mut controls_rx,&stopping,&auth_rx,None),stop);
        assert!(matches!(result,Ok(Operation::Stopped)));
        let view=player.handle().snapshot().ok().unwrap();
        assert_eq!(view.phase,"stopped");assert!(!view.failed&&!view.control_pending);
        assert!(source.cancelled());
        assert!(!player.handle().completion_snapshot().ok().unwrap().terminal_observed);
        drop(stopping_tx);
        player.close().await.ok().unwrap();session.shutdown();
    }
    #[test] fn admission_bounds_coalescing_and_pending_fences() {
        let mut s=state();let (tx,mut rx)=mpsc::channel(1);let mut v=request("seek");v["position_ms"]=99999.into();
        let r:Request=serde_json::from_value(v.clone()).unwrap();assert_eq!(admit_seek(&r,&mut s,&tx),Ok(true));assert_eq!(s.seek_target,Some((3,999)));
        v["position_ms"]=5.into();let r=serde_json::from_value(v).unwrap();assert_eq!(admit_seek(&r,&mut s,&tx),Ok(true));assert_eq!(s.seek_target,Some((3,5)));
        assert!(matches!(rx.try_recv(),Ok(Job::Seek)));assert!(rx.try_recv().is_err());
        for mutate in [(|s:&mut State|s.playback.load_pending=true) as fn(&mut State),|s|s.playback.failed=true,|s|s.load_queued=true,
            |s|s.playback.generation=4,|s|s.playback.phase="loading",|s|s.playback.duration_ms=None] {
            let mut s=state();mutate(&mut s);assert!(admit_seek(&r,&mut s,&tx).is_err());
        }
        let mut s=state();s.playback.phase="paused";assert!(admit_seek(&r,&mut s,&tx).is_ok());
    }
    #[test] fn requests_reject_extras_missing_null_and_stale_lyrics() {
        for command in ["seek","lyrics"] {
            let field=if command=="seek"{"position_ms"}else{"offset"};let mut v=request(command);v[field]=0.into();
            assert!(serde_json::from_value::<Request>(v.clone()).unwrap().validate().is_ok());
            for key in ["instance_id","generation",field] {let mut bad=v.clone();bad.as_object_mut().unwrap().remove(key);assert!(serde_json::from_value::<Request>(bad).unwrap().validate().is_err());}
            v[field]=Value::Null;assert!(serde_json::from_value::<Request>(v).is_err());
        }
        let mut v=request("lyrics");v["offset"]=0.into();let r=serde_json::from_value(v).unwrap();let mut s=state();s.playback.generation=4;
        assert_eq!(lyrics_reply(&r,&mut s)["error"],"stale_playback");
        let mut v=request("status");v["position_ms"]=0.into();assert!(serde_json::from_value::<Request>(v).unwrap().validate().is_err());
    }
}
