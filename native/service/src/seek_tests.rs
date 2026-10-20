use super::*;
use crate::audio_transport as wire;
use std::{os::fd::AsRawFd,io::{Read,Write},os::unix::{net::UnixListener,fs::{DirBuilderExt,PermissionsExt}}};
fn cancel()->Cancellation {Box::pin(std::future::pending())}

#[tokio::test(start_paused=true)]
async fn seek_watchdog_tracks_consumption_but_never_extends_the_absolute_bound() {
    let mut watch=SeekWatchdog::new(Some(u32::MAX));
    for bytes in 0..13 {
        tokio::time::advance(Duration::from_secs(4)).await;
        assert!(!watch.expired(Some(bytes))); // Includes wrapping the 32-bit counter.
    }
    tokio::time::advance(Duration::from_secs(3)).await;
    assert!(watch.expired(Some(99))); // Continuous progress still stops at 55 seconds.
    let mut stalled=SeekWatchdog::new(Some(7));
    tokio::time::advance(Duration::from_millis(4999)).await;
    assert!(!stalled.expired(Some(7)));
    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(stalled.expired(Some(7)));
    let mut unavailable=SeekWatchdog::new(None);
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(unavailable.expired(None));
}

async fn controlled_paused(player:&ResidentPlayer)->librespot_playback::player::FixtureSeekSource {
    let source=librespot_playback::player::FixtureSeekSource::default();
    player.enqueue_strict_ogg_source_fixture(crate::strict_ogg_fixtures::raw_encoded(),None,false,0,true,Some(source.clone()))
        .ok().unwrap().await.unwrap().unwrap();
    player.handle.wait_for("paused",2,&mut cancel()).await.ok().unwrap();
    source
}

#[tokio::test(flavor="current_thread")]
async fn seek_delayed_source_progress_survives_old_ten_second_ack_deadline() {
    let session=Session::new(Default::default(),None);
    let mut player=ResidentPlayer::new(session.clone());
    let source=controlled_paused(&player).await;
    source.throttle(90);
    let generation=player.handle.snapshot().ok().unwrap().generation;
    let started=Instant::now();
    let mut cancellation=cancel();
    let seek=player.seek(generation,2900,&mut cancellation);
    // The actor timer keeps running throughout synchronous decoder replay.
    let heartbeat=async {tokio::time::sleep(Duration::from_secs(10)).await;
        let view=player.handle.snapshot().ok().unwrap();
        assert!(view.control_pending&&!view.failed);assert!(!source.cancelled());};
    let (result,())=tokio::join!(seek,heartbeat);
    assert!(result.is_ok());assert!(started.elapsed()>Duration::from_secs(10));
    let view=player.handle.snapshot().ok().unwrap();
    assert_eq!(view.phase,"paused");assert!(!view.failed&&!view.control_pending);
    assert!(view.position_ms.abs_diff(2900)<100);
    assert!(!player.handle.completion_snapshot().ok().unwrap().terminal_observed);
    source.throttle(0);
    player.seek(generation,500,&mut cancel()).await.ok().unwrap();
    player.resume(&mut cancel()).await.ok().unwrap();
    player.pause(&mut cancel()).await.ok().unwrap();
    player.stop(&mut cancel()).await.ok().unwrap();
    player.close().await.ok().unwrap();session.shutdown();
}

#[tokio::test(flavor="current_thread")]
async fn seek_stall_and_cancellation_stop_cleanly_and_allow_a_fresh_track() {
    let session=Session::new(Default::default(),None);
    let mut player=ResidentPlayer::new(session.clone());
    for cancel_early in [false,true] {
        let source=controlled_paused(&player).await;
        source.throttle(60_000);
        let generation=player.handle.snapshot().ok().unwrap().generation;
        let mut cancellation:Cancellation=if cancel_early {Box::pin(async {tokio::time::sleep(Duration::from_millis(100)).await;Ok(())})}else{cancel()};
        let started=Instant::now();
        player.seek(generation,2900,&mut cancellation).await.ok().unwrap();
        assert!(started.elapsed()<Duration::from_secs(if cancel_early {2}else{7}));
        assert!(source.cancelled());
        let view=player.handle.snapshot().ok().unwrap();
        assert_eq!(view.phase,"stopped");assert!(!view.failed&&!view.control_pending&&!view.sink_running);
        assert_eq!(view.position_ms,0); // No invented successful rebase.
        assert!(player.handle.structural_snapshot().ok().unwrap().is_none());
        assert!(!player.handle.completion_snapshot().ok().unwrap().terminal_observed);
        let reads=source.reads();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(source.reads(),reads); // Decoder/source retired.
    }
    let source=controlled_paused(&player).await;
    let generation=player.handle.snapshot().ok().unwrap().generation;
    player.seek(generation,500,&mut cancel()).await.ok().unwrap();
    player.resume(&mut cancel()).await.ok().unwrap();
    player.pause(&mut cancel()).await.ok().unwrap();
    player.stop(&mut cancel()).await.ok().unwrap();
    assert!(source.cancelled());
    player.close().await.ok().unwrap();session.shutdown();
}

#[tokio::test(flavor="current_thread")]
async fn seek_in_flight_stop_preempts_decoder_without_terminal_or_late_rebase() {
    let session=Session::new(Default::default(),None);
    let mut player=ResidentPlayer::new(session.clone());
    let source=controlled_paused(&player).await;
    source.throttle(60_000);
    let generation=player.handle.snapshot().ok().unwrap().generation;
    let mut cancellation=cancel();
    let seek=player.seek(generation,2900,&mut cancellation);
    let stop=async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let started=Instant::now();
        player.stop(&mut cancel()).await.ok().unwrap();
        assert!(started.elapsed()<Duration::from_secs(1));
    };
    let (result,())=tokio::join!(seek,stop);assert!(result.is_ok());
    assert!(source.cancelled());
    let view=player.handle.snapshot().ok().unwrap();
    assert_eq!(view.phase,"stopped");assert!(!view.failed&&!view.control_pending);
    assert_eq!(view.position_ms,0);
    assert!(!player.handle.completion_snapshot().ok().unwrap().terminal_observed);
    player.close().await.ok().unwrap();session.shutdown();
}

#[tokio::test(flavor="current_thread")]
async fn seek_watchdog_drains_live_helper_and_releases_it_for_next_track() {
    let dir=std::env::temp_dir().join(format!("disc-seek-stall-helper-{}",std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let path=dir.join("helper.sock");let listener=UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
    let (stopping,stop_pending)=tokio::sync::oneshot::channel();
    let peer=std::thread::spawn(move || {
        let mut stops=0;
        let mut stopping=Some(stopping);
        for _ in 0..2 {
            let mut starts=0;let mut samples=0;
            let (mut stream,_)=listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
            loop {
                let mut h=[0;12];stream.read_exact(&mut h).unwrap();
                let length=u32::from_le_bytes(h[8..].try_into().unwrap()) as usize;
                assert_eq!(h,wire::header(h[5],length));assert!(length<=4096);
                let mut body=vec![0;length];stream.read_exact(&mut body).unwrap();
                assert!(matches!(h[5],wire::START|wire::DATA|wire::STOP));
                if h[5]==wire::START {starts+=1;assert_eq!(length,8);}
                if h[5]==wire::DATA {assert!(length>0);samples+=length;}
                if h[5]==wire::STOP && stops==0 {
                    stopping.take().unwrap().send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(200));
                }
                stream.write_all(&wire::header(h[5]|0x80,0)).unwrap();
                if h[5]==wire::STOP {assert_eq!(starts,1);assert!(samples>0);stops+=1;break;}
            }
        }
        stops
    });
    let session=Session::new(Default::default(),None);
    let mut player=ResidentPlayer::new_helper_fixture(session.clone(),path.clone()).ok().unwrap();
    let source=controlled_paused(&player).await;
    player.resume(&mut cancel()).await.ok().unwrap();
    source.throttle(60_000);
    let generation=player.handle.snapshot().ok().unwrap().generation;
    let mut cancellation=cancel();
    let seek=player.seek(generation,2900,&mut cancellation);
    let user_stop=async {
        stop_pending.await.unwrap();
        // The watchdog has sent Stop but its ACK has not arrived. Joining this
        // control must not produce Busy and poison the otherwise reusable player.
        player.stop(&mut cancel()).await.ok().unwrap();
    };
    let (result,())=tokio::join!(seek,user_stop);assert!(result.is_ok());
    let view=player.handle.snapshot().ok().unwrap();
    assert_eq!(view.phase,"stopped");assert!(!view.failed&&!view.control_pending&&!view.sink_running);
    assert!(source.cancelled());
    assert_eq!(player.completion_fixture_stats().ok().unwrap().2,1);
    assert!(!player.handle.completion_snapshot().ok().unwrap().terminal_observed);
    controlled_paused(&player).await;
    let next_generation=player.handle.snapshot().ok().unwrap().generation;
    assert!(next_generation>generation);
    player.seek(next_generation,500,&mut cancel()).await.ok().unwrap();
    player.resume(&mut cancel()).await.ok().unwrap();
    player.pause(&mut cancel()).await.ok().unwrap();
    player.stop(&mut cancel()).await.ok().unwrap();
    player.close().await.ok().unwrap();session.shutdown();
    assert_eq!(peer.join().unwrap(),2);
    std::fs::remove_file(path).unwrap();std::fs::remove_dir(dir).unwrap();
}

#[test] fn position_rebases_forward_backward_and_clamps_without_resetting_pcm_evidence() {
    let baseline=100000;
    assert_eq!(rebased_position(baseline,baseline,1500,Some(3000)),1500);
    assert_eq!(rebased_position(baseline+2*(DOWNSTREAM_FRAMES+4410),baseline,100,Some(3000)),200);
    assert_eq!(rebased_position(u64::MAX,baseline,2999,Some(3000)),3000);
    assert_eq!(rebased_position(baseline,baseline,0,Some(3000)),0);
}

#[tokio::test(flavor="current_thread")]
async fn seek_stop_during_flush_ack_suppresses_late_rebase_and_reuses_helper() {
    let dir=std::env::temp_dir().join(format!("disc-seek-stop-flush-{}",std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let path=dir.join("helper.sock");let listener=UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
    let (flushing,flush_pending)=tokio::sync::oneshot::channel();
    let (release_flush,flush_release)=std::sync::mpsc::channel();
    let (stopping,stop_pending)=tokio::sync::oneshot::channel();
    let (release_stop,stop_release)=std::sync::mpsc::channel();
    let peer=std::thread::spawn(move || {
        let mut flushing=Some(flushing);let mut stopping=Some(stopping);
        let mut flushes=0;let mut stops=0;
        for connection in 0..2 {
            let (mut stream,_)=listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut starts=0;let mut data=0;
            loop {
                let mut h=[0;12];stream.read_exact(&mut h).unwrap();
                let length=u32::from_le_bytes(h[8..].try_into().unwrap()) as usize;
                assert_eq!(h,wire::header(h[5],length));assert!(length<=4096);
                let mut body=vec![0;length];stream.read_exact(&mut body).unwrap();
                match h[5] {
                    wire::START=>{assert_eq!(length,8);starts+=1;},
                    wire::DATA=>{assert!(length>0);data+=1;},
                    wire::FLUSH=>{
                        assert_eq!(length,0);assert_eq!(connection,0);flushes+=1;
                        flushing.take().unwrap().send(()).unwrap();
                        flush_release.recv_timeout(Duration::from_secs(3)).unwrap();
                    },
                    wire::STOP=>{
                        assert_eq!(length,0);
                        if connection==0 {
                            stopping.take().unwrap().send(()).unwrap();
                            stop_release.recv_timeout(Duration::from_secs(3)).unwrap();
                        }
                        stops+=1;
                    },
                    _=>panic!("operation"),
                }
                stream.write_all(&wire::header(h[5]|0x80,0)).unwrap();
                if h[5]==wire::STOP {assert_eq!(starts,1);assert!(data>0);break;}
            }
        }
        (flushes,stops)
    });
    let session=Session::new(Default::default(),None);
    let mut player=ResidentPlayer::new_helper_fixture(session.clone(),path.clone()).ok().unwrap();
    let mut events=player.owner.as_ref().unwrap().player().ok().unwrap().get_player_event_channel();
    let source=controlled_paused(&player).await;
    player.resume(&mut cancel()).await.ok().unwrap();
    let generation=player.handle.snapshot().ok().unwrap().generation;
    let mut cancellation=cancel();
    let seek=player.seek(generation,2900,&mut cancellation);
    let stop=async {
        tokio::time::timeout(Duration::from_secs(2),flush_pending).await.unwrap().unwrap();
        let position=player.handle.snapshot().ok().unwrap().position_ms;
        // Admit Stop while the native thread is synchronously waiting for FLUSH.
        player.enqueue_control("stop").ok().unwrap();
        assert!(source.cancelled());
        assert!(player.handle.observation().ok().unwrap().1);
        let mut stop_cancellation=cancel();
        let joined_stop=player.stop(&mut stop_cancellation);
        tokio::pin!(joined_stop);
        tokio::select! {
            result=&mut joined_stop=>panic!("Stop completed before FLUSH ACK: {}",result.is_ok()),
            _=tokio::time::sleep(Duration::from_millis(30))=>{},
        }
        release_flush.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2),stop_pending).await.unwrap().unwrap();
        // STOP reaching the peer orders this inspection after native seek handling.
        while let Ok(event)=events.try_recv() {
            assert!(!matches!(event,PlayerEvent::Seeked {..}|PlayerEvent::TrackTerminated {..}|PlayerEvent::Stopped {..}),
                "unexpected event before STOP ACK: {event:?}");
        }
        assert_eq!(player.handle.snapshot().ok().unwrap().position_ms,position);
        assert_eq!(player.completion_fixture_stats().ok().unwrap().2,0);
        // Also cover a callback already in flight when Stop wins the model lock.
        let (native_id,track)={
            let model=player.handle.model.lock().unwrap();
            (model.native_id.unwrap(),SpotifyUri::from_uri(&model.track).unwrap())
        };
        player.handle.on_event(&PlayerEvent::Seeked {play_request_id:native_id,track_id:track,position_ms:2900});
        {
            let model=player.handle.model.lock().unwrap();
            assert!(model.seek_pending.is_some()&&!model.seek_completed);
        }
        assert_eq!(player.handle.snapshot().ok().unwrap().position_ms,position);
        tokio::select! {
            result=&mut joined_stop=>panic!("Stop completed before STOP ACK: {}",result.is_ok()),
            _=tokio::time::sleep(Duration::from_millis(30))=>{},
        }
        release_stop.send(()).unwrap();
        joined_stop.await.ok().unwrap();
        assert_eq!(player.handle.snapshot().ok().unwrap().position_ms,position);
    };
    let (result,())=tokio::join!(seek,stop);assert!(result.is_ok());
    let view=player.handle.snapshot().ok().unwrap();
    assert_eq!(view.phase,"stopped");assert!(!view.failed&&!view.control_pending&&!view.sink_running);
    assert_eq!(player.completion_fixture_stats().ok().unwrap().2,1);
    assert!(!player.handle.completion_snapshot().ok().unwrap().terminal_observed);
    assert!(player.handle.structural_snapshot().ok().unwrap().is_none());
    controlled_paused(&player).await;
    let next_generation=player.handle.snapshot().ok().unwrap().generation;
    assert!(next_generation>generation);
    player.seek(next_generation,500,&mut cancel()).await.ok().unwrap();
    player.resume(&mut cancel()).await.ok().unwrap();
    player.pause(&mut cancel()).await.ok().unwrap();
    player.stop(&mut cancel()).await.ok().unwrap();
    player.close().await.ok().unwrap();session.shutdown();
    assert_eq!(peer.join().unwrap(),(1,2));
    std::fs::remove_file(path).unwrap();std::fs::remove_dir(dir).unwrap();
}

#[tokio::test(flavor="current_thread")]
async fn real_decoder_seek_flush_pause_rebase_and_single_natural_end() {
    let dir=std::env::temp_dir().join(format!("disc-v83-seek-{}",std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let path=dir.join("helper.sock");let listener=UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
    let peer=std::thread::spawn(move || {
        let mut flushes=0;let mut stops=0;let mut data=0;
        // Pause tears down; resume opens a fresh DSCP/RTSP stream.
        for _ in 0..2 {
            let (mut stream,_)=listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            loop {
                let mut h=[0;12];stream.read_exact(&mut h).unwrap();let length=u32::from_le_bytes(h[8..].try_into().unwrap()) as usize;
                assert_eq!(h,wire::header(h[5],length));assert!(length<=4096);
                let mut body=vec![0;length];stream.read_exact(&mut body).unwrap();
                match h[5] {wire::START=>assert_eq!(length,8),wire::DATA=>{assert!(length>0);data+=1;},
                    wire::FLUSH=>{
                        assert_eq!(length,0);flushes+=1;
                        // No post-seek PCM may cross the transport before the exact FLUSH ACK.
                        std::thread::sleep(Duration::from_millis(20));let mut byte=0u8;
                        let pending=unsafe{libc::recv(stream.as_raw_fd(),(&mut byte as *mut u8).cast(),1,libc::MSG_DONTWAIT|libc::MSG_PEEK)};
                        assert_eq!(pending,-1);assert_eq!(std::io::Error::last_os_error().kind(),std::io::ErrorKind::WouldBlock);
                    },wire::STOP=>{assert_eq!(length,0);stops+=1;},_=>panic!("operation")}
                stream.write_all(&wire::header(h[5]|0x80,0)).unwrap();
                if h[5]==wire::STOP{break;}
            }
        }
        (flushes,stops,data)
    });
    let session=Session::new(librespot_core::config::SessionConfig::default(),None);
    let mut player=ResidentPlayer::new_helper_fixture(session.clone(),path.clone()).ok().unwrap();
    // Idle/load-pending seek must never send a decoder command.
    assert!(player.seek(1,10,&mut cancel()).await.is_err());
    let loaded=player.enqueue_strict_ogg_fixture(crate::strict_ogg_fixtures::raw_encoded(),None).ok().unwrap();
    loaded.await.unwrap().unwrap();
    player.handle.model.lock().unwrap().duration_ms=Some(3001);
    player.handle.wait_for("playing",2,&mut cancel()).await.ok().unwrap();
    let generation=player.handle.snapshot().ok().unwrap().generation;
    assert!(player.seek(generation+1,500,&mut cancel()).await.is_err());
    for position in [1000,100,1500] {
        player.seek(generation,position,&mut cancel()).await.ok().unwrap();
        let v=player.handle.snapshot().ok().unwrap();assert_eq!(v.generation,generation);assert!(!v.control_pending&&!v.failed);
        assert!(v.position_ms.abs_diff(position as u64)<100,"position {} for {}",v.position_ms,position);
    }
    player.pause(&mut cancel()).await.ok().unwrap();
    let samples=player.handle.snapshot().ok().unwrap().pcm_samples;
    player.seek(generation,300,&mut cancel()).await.ok().unwrap();
    let paused=player.handle.snapshot().ok().unwrap();assert_eq!(paused.phase,"paused");assert_eq!(paused.pcm_samples,samples);assert!(!paused.sink_running);
    assert!(paused.position_ms.abs_diff(300)<100);
    tokio::time::sleep(Duration::from_millis(30)).await;assert_eq!(player.handle.snapshot().ok().unwrap().position_ms,paused.position_ms);
    player.resume(&mut cancel()).await.ok().unwrap();
    player.seek(generation,2900,&mut cancel()).await.ok().unwrap();
    let end=tokio::time::Instant::now()+Duration::from_secs(4);
    loop {if player.handle.completion_snapshot().ok().unwrap().terminal_observed{break;}
        assert!(tokio::time::Instant::now()<end);tokio::time::sleep(Duration::from_millis(5)).await;}
    let terminal=player.handle.completion_snapshot().ok().unwrap();
    assert_eq!(terminal.reason,"decoder_exhausted");assert!(!terminal.failed&&terminal.helper_stop_ack&&terminal.sink_stop_ack);
    assert!(!terminal.decoder_integrity_verified);
    let proof=player.handle.structural_snapshot().ok().unwrap().unwrap();
    assert!(!proof.complete_for(proof.play_request_id));assert!(proof.exhausted_after_seek_for(proof.play_request_id));
    let mut bad=proof;bad.witness.source_eof_verified=false;assert!(!bad.exhausted_after_seek_for(proof.play_request_id));
    assert!(!proof.exhausted_after_seek_for(proof.play_request_id+1));
    let callbacks=player.handle.model.lock().unwrap().callbacks;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(player.handle.model.lock().unwrap().callbacks,callbacks);assert_eq!(player.handle.completion_snapshot().ok().unwrap().pcm_samples,terminal.pcm_samples);
    player.close().await.ok().unwrap();session.shutdown();
    let (flushes,stops,data)=peer.join().unwrap();assert_eq!(flushes,4);assert_eq!(stops,2);assert!(data>0);
    std::fs::remove_file(path).unwrap();std::fs::remove_dir(dir).unwrap();
}
