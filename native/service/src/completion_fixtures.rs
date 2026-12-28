//! Actual encoded completion/control fixtures plus explicitly uncertified scripted negatives.
//! Public generated PCM stays in RAM; no codec-integrity certificate is claimed.
use crate::{Cancellation, Failure, Result, audio_transport as wire, resident_player::{CompletionView, ResidentPlayer}};
use librespot_core::{Session, config::SessionConfig};
use librespot_playback::player::FixtureDecoderStep as Step;
use serde::Serialize;
use std::{fs, io::{Read, Write}, os::unix::{fs::{DirBuilderExt, MetadataExt, PermissionsExt}, net::UnixListener}, path::{Path, PathBuf}, sync::mpsc, thread, time::{Duration, Instant}};

#[derive(Serialize)]
pub struct Proof {
    pub checks:u32, pub cases:u32, pub external_streams:u32, pub external_samples:u64, pub external_synthetic_frames:u64,
    pub failed_terminal_cases:u32, pub stop_ack_refusals:u32, pub stop_race_cases:u32,
    pub completion_wire_checks:u32, pub zero_output_refusals:u32,
    pub pause_race_cases:u32, pub same_track_reuse_cases:u32,
    pub missing_helper_refusals:u32, pub ingress_fence_pause_cases:u32,
    pub uncertified_decoder_refusals:u32,
}
fn fail()->Failure {Failure::new("completion_fixture",9)}
fn check(count:&mut u32, value:bool)->Result<()> {
    if !value {return Err(fail());} *count=count.checked_add(1).ok_or_else(fail)?; Ok(())
}
fn session()->Session {
    let mut config=SessionConfig::default(); config.autoplay=Some(false);
    config.tmp_dir=PathBuf::from("/scratch"); Session::new(config,None)
}
fn cancel()->Cancellation {Box::pin(std::future::pending())}
fn script(packets:usize, terminal:Step)->Vec<Step> {
    let mut steps=(0..packets).map(|_|Step::Samples(vec![0.25;882])).collect::<Vec<_>>();
    steps.push(terminal); steps
}
async fn install(player:&ResidentPlayer, steps:Vec<Step>)->Result<()> {
    tokio::time::timeout(Duration::from_secs(2),player.enqueue_completion_fixture(steps)?).await
        .map_err(|_|fail())?.map_err(|_|fail())?.map_err(|_|fail())
}
async fn terminal(player:&ResidentPlayer)->Result<CompletionView> {
    let until=Instant::now()+Duration::from_secs(3);
    loop {
        let view=player.handle().completion_snapshot()?;
        if view.terminal_observed {return Ok(view);}
        if Instant::now()>=until {return Err(fail());}
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}
async fn close(player:&mut ResidentPlayer, count:&mut u32)->Result<()> {
    let result=player.close().await;
    let view=player.handle().snapshot()?;
    check(count,result.is_ok() && view.phase=="closed" && view.join_complete && !view.sink_running && !view.control_pending && !view.load_pending)
}
async fn exhausted(player:&ResidentPlayer, samples:u64, count:&mut u32)->Result<CompletionView> {
    let view=terminal(player).await?;
    check(count,view.reason=="decoder_exhausted" && !view.failed && !view.decoder_integrity_verified)?;
    check(count,view.sink_stop_ack && view.helper_stop_ack)?;
    check(count,view.pcm_samples==samples && view.pcm_nonzero>0 && view.pcm_nonzero<=samples)?;
    let playback=player.handle().snapshot()?;
    check(count,playback.phase=="stopped" && !playback.sink_running && !playback.failed && !playback.control_pending && !playback.load_pending)?;
    let stats=player.completion_fixture_stats()?;
    check(count,stats.0 && stats.1 && stats.3>=4)?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let after=player.handle().snapshot()?;
    check(count,after.generation==view.generation && after.pcm_samples==samples && after.pcm_nonzero==view.pcm_nonzero && !after.sink_running)?;
    Ok(view)
}
async fn genuine(path:&Path, count:&mut u32)->Result<()> {
    let synthetic_before=crate::native_player::eos_synthetic_frames_fixture()?;
    let session=session();
    let constructed=ResidentPlayer::new_helper_fixture(session.clone(),path.to_owned());
    let mut player=match constructed {Ok(v)=>v,Err(error)=>{session.shutdown();return Err(error);}};
    let result=async {
        crate::strict_ogg_fixtures::install_encoded(&player,crate::strict_ogg_fixtures::short_encoded()?,None,false).await?;
        let first=exhausted(&player,crate::strict_ogg_fixtures::SHORT_FRAMES*2,count).await?;
        check(count,crate::native_player::eos_synthetic_frames_fixture()?.checked_sub(synthetic_before)==Some(17600))?;
        let first_evidence=player.handle().structural_snapshot()?.ok_or_else(fail)?;
        check(count,first_evidence.complete_for(first_evidence.play_request_id))?;
        check(count,player.completion_fixture_stats()?.2==1)?;
        player.stop(&mut cancel()).await?;
        let after=player.handle().completion_snapshot()?;
        check(count,after.reason==first.reason && after.generation==first.generation && after.pcm_samples==first.pcm_samples && after.sink_stop_ack && after.helper_stop_ack)?;
        check(count,player.completion_fixture_stats()?.2==1)?;
        crate::strict_ogg_fixtures::install_encoded(&player,crate::strict_ogg_fixtures::short_encoded()?,None,true).await?;
        let second=exhausted(&player,crate::strict_ogg_fixtures::SHORT_FRAMES*2,count).await?;
        check(count,crate::native_player::eos_synthetic_frames_fixture()?.checked_sub(synthetic_before)==Some(35200))?;
        let second_evidence=player.handle().structural_snapshot()?.ok_or_else(fail)?;
        check(count,second_evidence.complete_for(second_evidence.play_request_id)
            &&second_evidence.play_request_id!=first_evidence.play_request_id
            &&!first_evidence.complete_for(second_evidence.play_request_id))?;
        check(count,second.generation>first.generation)?;
        check(count,player.completion_fixture_stats()?.2==2)?;
        Ok(())
    }.await;
    let joined=close(&mut player,count).await; session.shutdown();
    result.and(joined)
}

#[derive(Clone,Copy)]
enum Reply {Normal, Wrong, Truncated, Eof, Withheld, Delayed, DataDelayed, ResumeRefused}
#[derive(Default)]
struct PeerCounts {starts:u32, chunks:u32, bytes:u32, stops:u32, refused_starts:u32}
struct Peer {
    dir:PathBuf, path:PathBuf, identity:(u64,u64),
    release:mpsc::Sender<()>, captured:mpsc::Receiver<()>,
    thread:Option<thread::JoinHandle<std::io::Result<PeerCounts>>>,
}
fn io_bad()->std::io::Error {std::io::Error::from(std::io::ErrorKind::InvalidData)}
fn serve(listener:UnixListener, reply:Reply, packets:Option<u32>, release:mpsc::Receiver<()>, captured:mpsc::Sender<()>)->std::io::Result<PeerCounts> {
    listener.set_nonblocking(true)?;
    let until=Instant::now()+Duration::from_secs(3);
    let mut stream=loop {
        match listener.accept() {Ok((v,_))=>break v,Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{
            if release.try_recv().is_ok() {return if packets.is_none() {Ok(PeerCounts::default())} else {Err(io_bad())};}
            if Instant::now()>=until {return Err(io_bad());}
            thread::sleep(Duration::from_millis(2));
        },Err(e)=>return Err(e)}
    };
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut counts=PeerCounts::default();
    loop {
        let mut h=[0u8;12]; stream.read_exact(&mut h)?;
        let length=u32::from_le_bytes(h[8..12].try_into().map_err(|_|io_bad())?) as usize;
        if h!=wire::header(h[5],length) || length>wire::PCM_BYTES {return Err(io_bad());}
        let mut body=vec![0;length]; stream.read_exact(&mut body)?;
        match h[5] {
            wire::START if counts.starts==0 && length==8=>{
                if body[..4]!=44100u32.to_le_bytes() || body[4..]!=[2,0,1,0] {return Err(io_bad());}
                counts.starts=1;
            },
            wire::DATA if counts.starts==1 && counts.stops==0 && counts.chunks<4096 && length>0 && length%4==0
                &&packets.is_none_or(|p|counts.chunks<p&&length==1764)=>{
                counts.chunks+=1; counts.bytes+=length as u32;
                if matches!(reply,Reply::DataDelayed|Reply::ResumeRefused)&&counts.chunks==2 {
                    let _=captured.send(());
                    release.recv_timeout(Duration::from_secs(2)).map_err(|_|io_bad())?;
                }
            },
            wire::STOP if counts.starts==1 && packets.is_none_or(|p|counts.chunks==p) && counts.stops==0 && length==0=>{
                counts.stops=1; let _=captured.send(());
                match reply {
                    Reply::Wrong=>{stream.write_all(&wire::header(wire::DATA|0x80,0))?;return Ok(counts);},
                    Reply::Truncated=>{stream.write_all(&wire::header(wire::STOP|0x80,0)[..6])?;return Ok(counts);},
                    Reply::Eof=>return Ok(counts),
                    Reply::Withheld=>{let _=release.recv_timeout(Duration::from_secs(2));return Ok(counts);},
                    Reply::Delayed=>{release.recv_timeout(Duration::from_secs(2)).map_err(|_|io_bad())?;},
                    Reply::Normal|Reply::DataDelayed|Reply::ResumeRefused=>{},
                }
                stream.write_all(&wire::header(wire::STOP|0x80,0))?;
                // A completed stream must close without a second STOP or late DATA.
                let mut extra=[0u8;1]; if stream.read(&mut extra)?!=0 {return Err(io_bad());}
                if matches!(reply,Reply::ResumeRefused) {
                    // Pause closes its acknowledged STOP connection; Resume must reconnect.
                    drop(stream);let until=Instant::now()+Duration::from_secs(2);
                    let mut resumed=loop {
                        match listener.accept() {Ok((v,_))=>break v,Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{
                            if release.try_recv().is_ok() || Instant::now()>=until {return Err(io_bad());}
                            thread::sleep(Duration::from_millis(2));
                        },Err(e)=>return Err(e)}
                    };
                    resumed.set_read_timeout(Some(Duration::from_secs(2)))?;
                    resumed.set_write_timeout(Some(Duration::from_secs(2)))?;
                    let mut header=[0u8;12];let mut geometry=[0u8;8];
                    resumed.read_exact(&mut header)?;resumed.read_exact(&mut geometry)?;
                    if header!=wire::header(wire::START,8) || geometry!=[0x44,0xac,0,0,2,0,1,0] {return Err(io_bad());}
                    counts.refused_starts=1;
                    // DSCP v2 defines only zero-length positive ACKs. A nonzero-length
                    // START reply is an explicit synthetic refusal, never a successful ACK.
                    resumed.write_all(&wire::header(wire::START|0x80,4))?;
                    if resumed.read(&mut extra)?!=0 {return Err(io_bad());}
                }
                return Ok(counts);
            },
            _=>return Err(io_bad()),
        }
        stream.write_all(&wire::header(h[5]|0x80,0))?;
    }
}
impl Peer {
    fn new(index:u32, reply:Reply, packets:u32)->Result<Self> {Self::build(index,reply,Some(packets))}
    fn encoded(index:u32,reply:Reply)->Result<Self> {Self::build(index,reply,None)}
    fn build(index:u32, reply:Reply, packets:Option<u32>)->Result<Self> {
        let dir=PathBuf::from(format!("/private/disc-completion-{}-{index}",std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).map_err(|_|fail())?;
        let identity=fs::symlink_metadata(&dir).map(|m|(m.dev(),m.ino())).map_err(|_|fail())?;
        let path=dir.join("audio.sock");
        let listener=match UnixListener::bind(&path) {Ok(v)=>v,Err(_)=>{let _=fs::remove_dir(&dir);return Err(fail());}};
        if fs::set_permissions(&path,fs::Permissions::from_mode(0o600)).is_err() {
            drop(listener);let _=fs::remove_file(&path);let _=fs::remove_dir(&dir);return Err(fail());
        }
        let (send,receive)=mpsc::channel(); let (seen,captured)=mpsc::channel();
        let thread=thread::spawn(move||serve(listener,reply,packets,receive,seen));
        Ok(Self {dir,path,identity,release:send,captured,thread:Some(thread)})
    }
    async fn wait_stop(&self)->Result<()> {self.wait_capture().await}
    async fn wait_capture(&self)->Result<()> {
        let until=Instant::now()+Duration::from_secs(2);
        loop {match self.captured.try_recv() {Ok(())=>return Ok(()),Err(mpsc::TryRecvError::Disconnected)=>return Err(fail()),Err(_)=>{}}
            if Instant::now()>=until {return Err(fail());} tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
    fn finish(&mut self)->Result<PeerCounts> {
        let _=self.release.send(());
        self.thread.take().ok_or_else(fail)?.join().map_err(|_|fail())?.map_err(|_|fail())
    }
    fn remove(&self)->Result<()> {
        let metadata=fs::symlink_metadata(&self.dir).map_err(|_|fail())?;
        if (metadata.dev(),metadata.ino())!=self.identity || !metadata.is_dir() || metadata.file_type().is_symlink() {return Err(fail());}
        fs::remove_file(&self.path).map_err(|_|fail())?;
        fs::remove_dir(&self.dir).map_err(|_|fail())
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        let _=self.release.send(());
        if let Some(thread)=self.thread.take() {let _=thread.join();}
        // Owned generated paths only; successful removal is independently required by callers.
        let _=self.remove();
    }
}
async fn negative(index:u32, reply:Reply, packets:u32, step:Step, reason:&str, ack:bool, count:&mut u32)->Result<()> {
    let encoded_ack=matches!(reply,Reply::Wrong|Reply::Truncated|Reply::Eof|Reply::Withheld);
    let expected_samples=if encoded_ack {crate::strict_ogg_fixtures::SHORT_FRAMES*2} else {u64::from(packets)*882};
    let mut peer=if encoded_ack {Peer::encoded(index,reply)?} else {Peer::new(index,reply,packets)?}; let session=session();
    let constructed=ResidentPlayer::new_helper_fixture(session.clone(),peer.path.clone());
    let mut player=match constructed {Ok(v)=>v,Err(error)=>{session.shutdown();let _=peer.finish();let _=peer.remove();return Err(error);}};
    let result=async {
        if encoded_ack {crate::strict_ogg_fixtures::install_encoded(&player,crate::strict_ogg_fixtures::short_encoded()?,None,false).await?;}
        else {install(&player,script(packets as usize,step)).await?;}
        let view=terminal(&player).await?;
        check(count,view.reason==reason && view.failed && !view.decoder_integrity_verified)?;
        check(count,view.sink_stop_ack==ack && view.helper_stop_ack==ack)?;
        check(count,view.pcm_samples==expected_samples && if encoded_ack {view.pcm_nonzero>0&&view.pcm_nonzero<=view.pcm_samples} else {view.pcm_nonzero==view.pcm_samples})?;
        let playback=player.handle().snapshot()?;
        check(count,playback.failed && !playback.control_pending && !playback.load_pending)?;
        check(count,player.enqueue_completion_fixture(script(1,Step::Exhausted)).is_err())?;
        check(count,player.completion_fixture_stats()?.2==u64::from(ack))?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let after=player.handle().completion_snapshot()?;
        check(count,after.generation==view.generation && after.reason==view.reason && after.failed
            && after.pcm_samples==view.pcm_samples && after.pcm_nonzero==view.pcm_nonzero)?;
        Ok(())
    }.await;
    let _=peer.release.send(());
    let joined=close(&mut player,count).await; session.shutdown();
    let received=peer.finish(); let removed=peer.remove();
    result?;joined?;let received=received?;removed?;
    check(count,received.starts==1 && received.stops==1 && if encoded_ack {received.chunks>0&&u64::from(received.bytes)==expected_samples*2+17600*4} else {received.chunks==packets&&received.bytes==packets*1764})
}
/// Encoded container refusal through actual Player, never a forged completion witness.
pub(crate) async fn encoded_negative(index:u32,bytes:Vec<u8>,length:Option<u64>,count:&mut u32)->Result<()> {
    let mut peer=Peer::encoded(index,Reply::Normal)?;let session=session();
    let constructed=ResidentPlayer::new_helper_fixture(session.clone(),peer.path.clone());
    let mut player=match constructed {Ok(v)=>v,Err(error)=>{session.shutdown();let _=peer.finish();let _=peer.remove();return Err(error);}};
    let result=async {
        let _installation=crate::strict_ogg_fixtures::install_encoded(&player,bytes,length,false).await;
        // Bad source metadata may refuse construction; malformed later pages are
        // installed, then fail inside the actual decoder poll. Both must fail closed.
        let until=Instant::now()+Duration::from_secs(8);
        loop {
            let view=player.handle().snapshot()?;if view.failed {break;}
            if Instant::now()>=until {return Err(fail());}
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let view=player.handle().snapshot()?;let completion=player.handle().completion_snapshot()?;
        check(count,view.failed&&!view.control_pending&&!view.load_pending)?;
        check(count,completion.terminal_observed&&completion.failed&&completion.reason=="read_failure"
            &&!completion.decoder_integrity_verified)?;
        check(count,player.handle().structural_snapshot()?.is_none())?;
        check(count,!completion.sink_stop_ack||completion.helper_stop_ack)?;
        check(count,player.enqueue_strict_ogg_fixture(crate::strict_ogg_fixtures::short_encoded()?,None).is_err())?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let after=player.handle().snapshot()?;
        check(count,after.failed&&after.generation==view.generation&&after.pcm_samples==view.pcm_samples
            &&after.pcm_nonzero==view.pcm_nonzero&&!after.sink_running)?;
        Ok(())
    }.await;
    let joined=close(&mut player,count).await;session.shutdown();
    let received=peer.finish();let removed=peer.remove();
    result?;joined?;let received=received?;removed?;
    check(count,(received.starts==0&&received.chunks==0&&received.bytes==0&&received.stops==0)
        ||(received.starts==1&&received.stops==1&&received.chunks<=4096&&received.bytes%4==0))
}

/// The shared production initial-position path must refuse MAX, never clamp to zero.
/// Valid encoded headers are retained; bind fails before decoding or helper START.
pub(crate) async fn initial_position_refusal(bytes:Vec<u8>,count:&mut u32)->Result<()> {
    let mut peer=Peer::encoded(61,Reply::Normal)?;let session=session();
    let constructed=ResidentPlayer::new_helper_fixture(session.clone(),peer.path.clone());
    let mut player=match constructed {Ok(v)=>v,Err(error)=>{session.shutdown();let _=peer.finish();let _=peer.remove();return Err(error);}};
    let result=async {
        let receiver=player.enqueue_strict_ogg_position_fixture(bytes,None,u32::MAX)?;
        let installation=tokio::time::timeout(Duration::from_secs(3),receiver).await
            .map_err(|_|fail())?.map_err(|_|fail())?;
        check(count,installation.is_err())?;
        let completion=crate::strict_ogg_fixtures::terminal(&player).await?;
        let view=player.handle().snapshot()?;
        check(count,view.phase=="failed"&&view.failed&&view.generation>0&&!view.sink_running
            &&!view.control_pending&&!view.load_pending&&view.pcm_samples==0&&view.pcm_nonzero==0)?;
        check(count,completion.generation==view.generation&&completion.terminal_observed
            &&completion.failed&&completion.reason=="read_failure"&&!completion.decoder_integrity_verified)?;
        check(count,completion.sink_stop_ack&&!completion.helper_stop_ack
            &&completion.pcm_samples==0&&completion.pcm_nonzero==0)?;
        check(count,player.handle().structural_snapshot()?.is_none())?;
        let stats=player.completion_fixture_stats()?;
        // Exactly Loading's request identity, Loading, and one failed terminal; no Playing.
        check(count,stats.0&&stats.2==0&&stats.3==3)?;
        check(count,player.enqueue_strict_ogg_fixture(crate::strict_ogg_fixtures::short_encoded()?,None).is_err())?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let after=player.handle().snapshot()?;let after_completion=player.handle().completion_snapshot()?;
        check(count,after.phase=="failed"&&after.failed&&after.generation==view.generation
            &&!after.sink_running&&!after.control_pending&&!after.load_pending
            &&after.pcm_samples==0&&after.pcm_nonzero==0)?;
        check(count,after_completion.generation==completion.generation&&after_completion.reason=="read_failure"
            &&after_completion.terminal_observed&&after_completion.failed&&after_completion.sink_stop_ack
            &&!after_completion.helper_stop_ack&&after_completion.pcm_samples==0&&after_completion.pcm_nonzero==0
            &&player.completion_fixture_stats()?.3==stats.3&&player.handle().structural_snapshot()?.is_none())?;
        Ok(())
    }.await;
    let joined=close(&mut player,count).await;session.shutdown();
    let received=peer.finish();let removed=peer.remove();
    result?;joined?;let received=received?;removed?;
    check(count,received.starts==0&&received.chunks==0&&received.bytes==0&&received.stops==0)
}

/// Actual encoded Pause/Resume: a refused second START destroys the paused request.
pub(crate) async fn resume_start_refusal(bytes:Vec<u8>,count:&mut u32)->Result<()> {
    let mut peer=Peer::encoded(62,Reply::ResumeRefused)?;let session=session();
    let constructed=ResidentPlayer::new_helper_fixture(session.clone(),peer.path.clone());
    let mut player=match constructed {Ok(v)=>v,Err(error)=>{session.shutdown();let _=peer.finish();let _=peer.remove();return Err(error);}};
    let result=async {
        crate::strict_ogg_fixtures::install_encoded(&player,bytes,None,false).await?;
        peer.wait_capture().await?;
        let before=player.handle().snapshot()?;
        check(count,before.phase=="playing"&&before.sink_running&&!before.failed&&!before.control_pending
            &&!before.load_pending&&before.pcm_samples>0&&before.pcm_nonzero>0)?;
        let pending=player.handle().completion_snapshot()?;
        check(count,!pending.terminal_observed&&pending.reason=="none"&&player.handle().structural_snapshot()?.is_none())?;
        let mut cancellation=cancel();
        let (paused,released)=tokio::join!(player.pause(&mut cancellation),async {
            tokio::time::sleep(Duration::from_millis(30)).await;peer.release.send(()).map_err(|_|fail())
        });
        check(count,paused.is_ok())?;released?;
        let paused=player.handle().snapshot()?;
        check(count,paused.phase=="paused"&&!paused.failed&&!paused.sink_running&&!paused.control_pending
            &&!paused.load_pending&&paused.generation==before.generation&&paused.pcm_samples>before.pcm_samples
            &&paused.pcm_nonzero>=before.pcm_nonzero&&paused.pcm_samples<crate::strict_ogg_fixtures::RAW_FRAMES*2)?;
        let stats=player.completion_fixture_stats()?;
        check(count,stats.0&&stats.2==1)?;
        let paused_completion=player.handle().completion_snapshot()?;
        check(count,!paused_completion.terminal_observed&&paused_completion.reason=="none"
            &&player.handle().structural_snapshot()?.is_none())?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let after_pause=player.handle().snapshot()?;
        check(count,after_pause.phase=="paused"&&!after_pause.sink_running&&!after_pause.failed
            &&after_pause.pcm_samples==paused.pcm_samples&&after_pause.pcm_nonzero==paused.pcm_nonzero)?;
        check(count,player.resume(&mut cancel()).await.is_err())?;
        let completion=crate::strict_ogg_fixtures::terminal(&player).await?;
        check(count,completion.reason=="sink_failure"&&completion.failed&&completion.terminal_observed
            &&!completion.sink_stop_ack&&!completion.helper_stop_ack&&!completion.decoder_integrity_verified
            &&stats.3.checked_add(1)==Some(player.completion_fixture_stats()?.3))?;
        check(count,completion.generation==paused.generation&&completion.pcm_samples==paused.pcm_samples
            &&completion.pcm_nonzero==paused.pcm_nonzero)?;
        let failed=player.handle().snapshot()?;
        check(count,failed.phase=="failed"&&failed.failed&&!failed.sink_running&&!failed.control_pending
            &&!failed.load_pending&&failed.generation==paused.generation)?;
        check(count,player.handle().structural_snapshot()?.is_none())?;
        check(count,player.resume(&mut cancel()).await.is_err()
            &&player.enqueue_strict_ogg_fixture(crate::strict_ogg_fixtures::short_encoded()?,None).is_err())?;
        let callbacks=player.completion_fixture_stats()?.3;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let stable=player.handle().snapshot()?;let record=player.handle().completion_snapshot()?;
        check(count,stable.phase=="failed"&&stable.failed&&!stable.sink_running&&!stable.control_pending&&!stable.load_pending
            &&stable.pcm_samples==paused.pcm_samples&&stable.pcm_nonzero==paused.pcm_nonzero
            &&record.generation==completion.generation&&record.reason=="sink_failure"&&record.failed
            &&record.pcm_samples==paused.pcm_samples&&record.pcm_nonzero==paused.pcm_nonzero
            &&player.completion_fixture_stats()?.2==1&&player.completion_fixture_stats()?.3==callbacks
            &&player.handle().structural_snapshot()?.is_none())?;
        Ok(paused.pcm_samples)
    }.await;
    let _=peer.release.send(());
    let joined=close(&mut player,count).await;session.shutdown();
    let received=peer.finish();let removed=peer.remove();
    let samples=result?;joined?;let received=received?;removed?;
    check(count,received.starts==1&&received.chunks==2&&received.bytes%4==0
        &&u64::from(received.bytes)==samples*2&&received.stops==1&&received.refused_starts==1)
}

/// Hold a real decoded DATA ACK, then enqueue actual Player::seek from Playing.
/// Invalid seek must end this exact request once, ACK STOP, and admit no late PCM.
pub(crate) async fn player_failed_seek(count:&mut u32)->Result<()> {
    let mut peer=Peer::encoded(60,Reply::DataDelayed)?;let session=session();
    let constructed=ResidentPlayer::new_helper_fixture(session.clone(),peer.path.clone());
    let mut player=match constructed {Ok(v)=>v,Err(error)=>{session.shutdown();let _=peer.finish();let _=peer.remove();return Err(error);}};
    let result=async {
        crate::strict_ogg_fixtures::install_encoded(&player,crate::strict_ogg_fixtures::raw_encoded(),None,false).await?;
        peer.wait_capture().await?;
        let before=player.handle().snapshot()?;
        check(count,before.phase=="playing"&&before.sink_running&&!before.failed
            &&!before.control_pending&&!before.load_pending&&before.pcm_samples>0&&before.pcm_nonzero>0)?;
        let pending=player.handle().completion_snapshot()?;
        check(count,!pending.terminal_observed&&pending.reason=="none"&&player.handle().structural_snapshot()?.is_none())?;
        player.fixture_seek(u32::MAX)?;
        check(count,player.handle().structural_snapshot()?.is_none())?;
        peer.release.send(()).map_err(|_|fail())?;
        let completion=crate::strict_ogg_fixtures::terminal(&player).await?;
        check(count,completion.reason=="read_failure"&&completion.failed&&!completion.decoder_integrity_verified
            &&completion.sink_stop_ack&&completion.helper_stop_ack)?;
        check(count,completion.generation==before.generation&&completion.pcm_samples>=before.pcm_samples
            &&completion.pcm_samples<crate::strict_ogg_fixtures::RAW_FRAMES*2&&completion.pcm_nonzero>0)?;
        let failed=player.handle().snapshot()?;
        check(count,failed.phase=="failed"&&failed.failed&&!failed.sink_running&&!failed.control_pending&&!failed.load_pending)?;
        check(count,player.handle().structural_snapshot()?.is_none())?;
        check(count,player.enqueue_strict_ogg_fixture(crate::strict_ogg_fixtures::short_encoded()?,None).is_err())?;
        let stats=player.completion_fixture_stats()?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let after=player.handle().completion_snapshot()?;let after_playback=player.handle().snapshot()?;
        check(count,after.generation==completion.generation&&after.reason==completion.reason&&after.failed
            &&after.pcm_samples==completion.pcm_samples&&after.pcm_nonzero==completion.pcm_nonzero
            &&after_playback.phase=="failed"&&!after_playback.sink_running&&player.completion_fixture_stats()?.3==stats.3)?;
        Ok(completion.pcm_samples)
    }.await;
    let _=peer.release.send(());
    let joined=close(&mut player,count).await;session.shutdown();
    let received=peer.finish();let removed=peer.remove();
    let samples=result?;joined?;let received=received?;removed?;
    check(count,received.starts==1&&received.chunks>=2&&received.stops==1&&u64::from(received.bytes)==samples*2)
}

async fn race(pause:bool, stamp_gate:bool, count:&mut u32)->Result<()> {
    let mut peer=Peer::encoded(if stamp_gate {14} else if pause {12} else {10},Reply::Delayed)?; let session=session();
    let constructed=ResidentPlayer::new_helper_fixture(session.clone(),peer.path.clone());
    let mut player=match constructed {Ok(v)=>v,Err(error)=>{session.shutdown();let _=peer.finish();let _=peer.remove();return Err(error);}};
    let result=async {
        let gate=if stamp_gate {Some(player.fixture_hold_terminal_callback()?)} else {None};
        crate::strict_ogg_fixtures::install_encoded(&player,crate::strict_ogg_fixtures::short_encoded()?,None,false).await?;
        let release=if let Some((stamped,release))=gate {
            // Qualify actual Playing while PCM is admitted but helper STOP ACK
            // is held. This prevents a scheduling-dependent Loading candidate.
            peer.wait_stop().await?;
            let playing=player.handle().snapshot()?;
            check(count,playing.phase=="playing" && playing.sink_running && !playing.failed
                && playing.pcm_samples==crate::strict_ogg_fixtures::SHORT_FRAMES*2 && playing.pcm_nonzero>0)?;
            peer.release.send(()).map_err(|_|fail())?;
            // Now STOP is acknowledged and ingress stamped before the model lock.
            // Pause must not discard this healthy terminal at its ingress fence.
            tokio::time::timeout(Duration::from_secs(2),stamped).await
                .map_err(|_|fail())?.map_err(|_|fail())?;
            release
        } else {peer.wait_stop().await?;peer.release.clone()};
        let before=player.handle().completion_snapshot()?;
        check(count,!before.terminal_observed && before.reason=="none")?;
        check(count,player.enqueue_completion_fixture(script(1,Step::Exhausted)).is_err())?;
        let mut cancellation=cancel();
        let (stopped,released)=tokio::join!(async {
            if pause {player.pause(&mut cancellation).await} else {player.stop(&mut cancellation).await}
        },async {
            tokio::time::sleep(Duration::from_millis(30)).await;release.send(()).map_err(|_|fail())
        });
        stopped?;released?;
        let view=player.handle().snapshot()?; let terminal=player.handle().completion_snapshot()?;
        check(count,view.phase=="stopped" && !view.failed && !view.sink_running && !view.control_pending && !view.load_pending)?;
        check(count,view.pcm_samples==crate::strict_ogg_fixtures::SHORT_FRAMES*2 && view.pcm_nonzero>0)?;
        check(count,!terminal.terminal_observed && terminal.reason=="none" && !terminal.decoder_integrity_verified
            &&player.handle().structural_snapshot()?.is_none())?;
        let stats=player.completion_fixture_stats()?;
        check(count,stats.0 && stats.1 && stats.2==1)?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let after=player.handle().snapshot()?;
        check(count,after.generation==view.generation && after.pcm_samples==view.pcm_samples && !after.sink_running && !after.failed)?;
        Ok(())
    }.await;
    let _=peer.release.send(()); let joined=close(&mut player,count).await;session.shutdown();
    let received=peer.finish();let removed=peer.remove();
    result?;joined?;let received=received?;removed?;
    check(count,received.starts==1 && received.chunks>0 && u64::from(received.bytes)==crate::strict_ogg_fixtures::SHORT_FRAMES*4+17600*4 && received.stops==1)
}

async fn missing_helper(count:&mut u32)->Result<()> {
    let session=session();let mut player=ResidentPlayer::new(session.clone());
    let result=async {
        crate::strict_ogg_fixtures::install_encoded(&player,crate::strict_ogg_fixtures::short_encoded()?,None,false).await?;
        let view=terminal(&player).await?;
        check(count,view.reason=="sink_stop_failure" && view.failed && !view.decoder_integrity_verified)?;
        // A genuine local sink stop cannot substitute for a remote helper ACK.
        check(count,view.sink_stop_ack && !view.helper_stop_ack)?;
        check(count,view.pcm_samples==crate::strict_ogg_fixtures::SHORT_FRAMES*2 && view.pcm_nonzero>0)?;
        let playback=player.handle().snapshot()?;
        check(count,playback.failed && !playback.sink_running && !playback.control_pending && !playback.load_pending)?;
        check(count,player.enqueue_completion_fixture(script(1,Step::Exhausted)).is_err())?;
        let stats=player.completion_fixture_stats()?;
        check(count,stats.0 && stats.2==0 && stats.3>=4)?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let after=player.handle().completion_snapshot()?;
        check(count,after.generation==view.generation && after.reason==view.reason && after.failed
            && after.pcm_samples==view.pcm_samples && after.pcm_nonzero==view.pcm_nonzero)?;
        Ok(())
    }.await;
    let joined=close(&mut player,count).await;session.shutdown();result.and(joined)
}

pub async fn checks(path:&Path)->Result<Proof> {
    crate::host_only(true)?;
    let mut count=0;
    let synthetic_before=crate::native_player::eos_synthetic_frames_fixture()?;
    genuine(path,&mut count).await?;
    let external_synthetic_frames=crate::native_player::eos_synthetic_frames_fixture()?.checked_sub(synthetic_before).ok_or_else(fail)?;
    check(&mut count,external_synthetic_frames==35200)?;
    negative(3,Reply::Normal,1,Step::ReadFailure,"read_failure",true,&mut count).await?;
    negative(4,Reply::Normal,1,Step::DecodeFailure,"decode_failure",true,&mut count).await?;
    negative(5,Reply::Normal,1,Step::InvalidPacket,"sample_failure",true,&mut count).await?;
    for (index,reply) in [(6,Reply::Wrong),(7,Reply::Truncated),(8,Reply::Eof),(9,Reply::Withheld)] {
        negative(index,reply,2,Step::Exhausted,"sink_stop_failure",false,&mut count).await?;
    }
    race(false,false,&mut count).await?;
    negative(11,Reply::Normal,0,Step::Exhausted,"read_failure",true,&mut count).await?;
    race(true,false,&mut count).await?;
    missing_helper(&mut count).await?;
    race(true,true,&mut count).await?;
    // Scripted exhaustion provides no strict structural evidence and must stay negative.
    negative(15,Reply::Normal,2,Step::Exhausted,"read_failure",true,&mut count).await?;
    let completion_wire_checks = crate::enrollment::completion_wire_fixture_checks().await?;
    count=count.checked_add(completion_wire_checks).ok_or_else(fail)?;
    Ok(Proof {checks:count,cases:15,external_streams:2,external_synthetic_frames,external_samples:crate::strict_ogg_fixtures::SHORT_FRAMES*4,
        failed_terminal_cases:10,stop_ack_refusals:4,stop_race_cases:1,completion_wire_checks,
        zero_output_refusals:1,pause_race_cases:1,same_track_reuse_cases:1,
        missing_helper_refusals:1,ingress_fence_pause_cases:1,uncertified_decoder_refusals:1})
}
