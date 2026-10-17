use super::*;
use librespot_core::config::SessionConfig;
fn session()->Session {Session::new(SessionConfig::default(),None)}
#[tokio::test(flavor="current_thread")]
async fn actual_failed_player_join_preserves_session_for_explicit_replacement() {
    let session=session();let mut player=ResidentPlayer::new_after(session.clone(),12).ok().unwrap();
    assert_eq!(player.handle().snapshot().ok().unwrap().generation,13);
    player.handle.latch_failure();assert!(player.retire_playback().await.is_ok());
    let old=player.handle().snapshot().ok().unwrap();assert!(old.failed&&old.join_complete&&!old.sink_running);
    assert!(!session.is_invalid());assert!(player.owner.is_none()&&player.closing.is_none());
    drop(player);assert!(!session.is_invalid());
    let mut fresh=ResidentPlayer::new_after(session.clone(),old.generation).ok().unwrap();
    let view=fresh.handle().snapshot().ok().unwrap();assert!(view.generation>old.generation);
    assert_eq!(view.phase,"idle");assert_eq!(view.pcm_samples,0);assert!(!view.failed);
    assert!(fresh.retire_playback().await.is_ok());assert!(!session.is_invalid());
    session.shutdown();
}
#[tokio::test(flavor="current_thread")]
async fn cancelled_join_observation_retains_owner_until_real_join() {
    let session=session();let release=Arc::new((Mutex::new(false),std::sync::Condvar::new()));
    let handle=PlaybackHandle::new();handle.model.lock().unwrap().controller.request_close().unwrap();
    let mut player=ResidentPlayer{owner:None,closing:Some(ClosingOwner::held_fixture(release.clone())),session:session.clone(),handle,prefetched:Mutex::new(None)};
    assert!(tokio::time::timeout(Duration::from_millis(20),player.retire_playback()).await.is_err());
    assert!(player.closing.is_some());assert!(!player.handle().snapshot().ok().unwrap().join_complete);
    assert!(!session.is_invalid());
    {let (lock,wake)=&*release;*lock.lock().unwrap()=true;wake.notify_all();}
    assert!(player.retire_playback().await.is_ok());assert!(player.handle().snapshot().ok().unwrap().join_complete);
    assert!(!session.is_invalid());session.shutdown();
}
#[test]
fn generation_exhaustion_refuses_before_player_construction() {
    assert!(Controller::fresh_after(u64::MAX).is_err());
    let model=Controller::fresh_after(42).unwrap();
    assert_eq!(model.snapshot().generation,43);assert_eq!(model.snapshot().phase,Phase::Idle);
}

#[test]
fn failure_interrupts_admission_without_fabricating_sink_stop_or_join() {
    use crate::native_player::PacedSink;
    use librespot_playback::audio_backend::Sink;
    let handle=PlaybackHandle::new();
    let generation=handle.model.lock().unwrap().controller
        .request_load("spotify:track:0000000000000000000001").unwrap();
    handle.output.begin_epoch(generation).unwrap();
    let mut sink=PacedSink::new(handle.output.clone());assert!(sink.start().is_ok());
    handle.model.lock().unwrap().controller.request_close().unwrap();
    handle.latch_failure();let view=handle.snapshot().ok().unwrap();
    assert!(view.failed&&view.sink_running&&view.load_pending&&view.control_pending);
    assert!(!view.join_complete);assert_eq!(view.phase,"failed");
    let output=handle.output.terminal_status().unwrap();
    assert!(!output.0&&output.3); // Interrupted admission, not a fabricated close.
    assert!(sink.stop().is_ok());assert!(!handle.snapshot().ok().unwrap().sink_running);
}
