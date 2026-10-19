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
async fn audio_containment_stale_socket_is_removed_only_after_reap_and_eof() {
    let (directory,mut owner)=fixture("early");
    let until=Instant::now()+Duration::from_secs(2);
    loop {if owner.poll().is_err(){break;}assert!(Instant::now()<until);tokio::time::sleep(TICK).await;}
    owner.failed=true;assert!(owner.shutdown().await.is_err());
    assert!(owner.exit.is_some());assert_eq!(owner.eof,[true;2]);assert!(owner.retired_for_retry());
    assert!(!directory.join("audio.sock").exists());
    drop(owner);fs::remove_dir(directory).unwrap();
}
#[tokio::test(flavor="current_thread")]
async fn audio_containment_live_child_is_not_retired() {
    let (directory,mut owner)=fixture("normal");
    let until=Instant::now()+Duration::from_secs(2);
    while !owner.ready {owner.poll().unwrap();assert!(Instant::now()<until);tokio::time::sleep(TICK).await;}
    assert!(!owner.retired_for_retry());assert!(owner.shutdown().await.is_ok());
    assert!(owner.retired_for_retry());drop(owner);fs::remove_dir(directory).unwrap();
}

#[tokio::test(flavor="current_thread")]
async fn audio_containment_replacement_inode_is_preserved() {
    let (directory,mut owner)=fixture("early");
    while owner.poll().is_ok(){tokio::time::sleep(TICK).await;}
    owner.failed=true;assert!(owner.shutdown().await.is_err());
    assert!(owner.socket.is_some());
    let original=directory.join("original.sock");
    fs::rename(&owner.path,&original).unwrap();
    let replacement=std::os::unix::net::UnixListener::bind(&owner.path).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&owner.path,fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!owner.retired_for_retry());assert!(owner.path.exists());
    drop(replacement);drop(owner);
    fs::remove_file(directory.join("audio.sock")).unwrap();fs::remove_file(original).unwrap();fs::remove_dir(directory).unwrap();
}
#[tokio::test(flavor="current_thread")]
async fn audio_containment_spawn_failures_retry_with_backoff_and_allow_a_later_request() {
    let (stop,stopped)=watch::channel(false);let mut attempts=0;let mut directory=None;
    let (result,())={
    let supervisor=supervise_helper(stopped,||{
        attempts+=1;
        if attempts<=4 {return Err(fault());}
        let (path,owner)=fixture("normal");directory=Some(path);Ok(owner)
    });
    tokio::pin!(supervisor);
    let driver=async {
        while RETRY.lock().unwrap().is_none(){tokio::task::yield_now().await;}
        let sender=RETRY.lock().unwrap().as_ref().unwrap().clone();
        let (reply,wait)=tokio::sync::oneshot::channel();sender.send(reply).await.unwrap();
        let start=tokio::time::Instant::now();
        assert!(!wait.await.unwrap());assert!(start.elapsed()>=Duration::from_secs(3));
        let (reply,wait)=tokio::sync::oneshot::channel();sender.send(reply).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(6),wait).await.unwrap().unwrap());
        assert!(available());stop.send_replace(true);
    };
    tokio::join!(&mut supervisor,driver)
    };assert!(result.is_err());
    assert_eq!(attempts,5);fs::remove_dir(directory.unwrap()).unwrap();
}
