use super::*;
use crate::audio_transport as wire;
use std::{os::fd::AsRawFd,io::{Read,Write},os::unix::{net::UnixListener,fs::{DirBuilderExt,PermissionsExt}}};
fn cancel()->Cancellation {Box::pin(std::future::pending())}

#[test] fn position_rebases_forward_backward_and_clamps_without_resetting_pcm_evidence() {
    let baseline=100000;
    assert_eq!(rebased_position(baseline,baseline,1500,Some(3000)),1500);
    assert_eq!(rebased_position(baseline+2*(DOWNSTREAM_FRAMES+4410),baseline,100,Some(3000)),200);
    assert_eq!(rebased_position(u64::MAX,baseline,2999,Some(3000)),3000);
    assert_eq!(rebased_position(baseline,baseline,0,Some(3000)),0);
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
