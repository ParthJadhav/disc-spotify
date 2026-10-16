// Included in the existing managed_audio::tests module; reuse its fake helper.
#[tokio::test(flavor="current_thread")]
async fn audio_containment_failed_health_can_have_positive_retirement() {
    let (directory,mut owner)=fixture("bad");
    let until=Instant::now()+Duration::from_secs(2);
    loop {if owner.poll().is_err(){break;}assert!(Instant::now()<until);tokio::time::sleep(TICK).await;}
    owner.failed=true;assert!(owner.shutdown().await.is_err());
    assert!(owner.exit.is_some());assert_eq!(owner.eof,[true;2]);
    assert!(owner.retired_for_retry());
    // No restart is performed by shutdown or this eligibility observation.
    owner.eof[1]=false;assert!(!owner.retired_for_retry());owner.eof[1]=true;
    drop(owner);fs::remove_dir(directory).unwrap();
}
#[tokio::test(flavor="current_thread")]
async fn audio_containment_stale_socket_blocks_retry_after_reap_and_eof() {
    let (directory,mut owner)=fixture("early");
    let until=Instant::now()+Duration::from_secs(2);
    loop {if owner.poll().is_err(){break;}assert!(Instant::now()<until);tokio::time::sleep(TICK).await;}
    owner.failed=true;assert!(owner.shutdown().await.is_err());
    assert!(owner.exit.is_some());assert_eq!(owner.eof,[true;2]);assert!(!owner.retired_for_retry());
    drop(owner);fs::remove_file(directory.join("audio.sock")).unwrap();fs::remove_dir(directory).unwrap();
}
#[tokio::test(flavor="current_thread")]
async fn audio_containment_live_child_is_not_retired() {
    let (directory,mut owner)=fixture("normal");
    let until=Instant::now()+Duration::from_secs(2);
    while !owner.ready {owner.poll().unwrap();assert!(Instant::now()<until);tokio::time::sleep(TICK).await;}
    assert!(!owner.retired_for_retry());assert!(owner.shutdown().await.is_ok());
    assert!(owner.retired_for_retry());drop(owner);fs::remove_dir(directory).unwrap();
}
