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
async fn interrupted_bind(mode: &str) -> (PathBuf, Owner) {
    let (directory, mut owner) = fixture(mode);
    while owner.poll().is_ok() {
        owner.activity(owner.deadline).await;
    }
    owner.failed = true;
    assert!(owner.shutdown().await.is_err());
    assert!(owner.exit.is_some() && owner.eof == [true; 2]);
    assert!(owner.socket.is_none() && !available());
    assert_eq!(fs::symlink_metadata(&owner.path).unwrap().mode() & 0o7777,
        if mode == "before-chmod" { 0o700 } else { 0o600 });
    (directory, owner)
}

#[tokio::test(flavor = "current_thread")]
async fn interrupted_bind_before_listening_requires_both_pipes_to_close() {
    for mode in ["before-listening", "before-chmod"] {
        let (directory, mut owner) = interrupted_bind(mode).await;
        owner.eof[1] = false;
        assert!(!owner.retired_for_retry());
        assert!(owner.path.exists());
        owner.eof[1] = true;
        assert!(owner.retired_for_retry(), "{mode} left a stranded socket");
        drop(owner);
        fs::remove_dir(directory).unwrap();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn interrupted_bind_never_claims_an_observed_live_replacement() {
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};
    let (directory, mut owner) = interrupted_bind("before-listening").await;
    fs::remove_file(&owner.path).unwrap();
    let original = directory.join("replacement.sock");
    let live = UnixListener::bind(&original).unwrap();
    fs::rename(original, &owner.path).unwrap();
    fs::set_permissions(&owner.path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!owner.retired_for_retry());
    drop(live);
    assert!(!owner.retired_for_retry());
    fs::remove_file(&owner.path).unwrap();
    assert!(owner.retired_for_retry());
    drop(owner);
    fs::remove_dir(directory).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn interrupted_bind_preserves_replaced_directory() {
    use std::os::unix::{fs::DirBuilderExt, fs::PermissionsExt, net::UnixListener};
    let (directory, mut owner) = interrupted_bind("before-chmod").await;
    let moved = directory.with_extension("original");
    fs::rename(&directory, &moved).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&directory).unwrap();
    drop(UnixListener::bind(&owner.path).unwrap());
    fs::set_permissions(&owner.path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!owner.retired_for_retry());
    fs::remove_file(&owner.path).unwrap();
    fs::remove_dir(directory).unwrap();
    fs::remove_file(moved.join("audio.sock")).unwrap();
    fs::remove_dir(moved).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn interrupted_bind_next_play_can_start_a_healthy_helper() {
    let _serial = SUPERVISOR_TEST.lock().await;
    let (stop, stopped) = watch::channel(false);
    let mut directory = None;
    let mut attempts = 0;
    let supervisor = supervise_helper(stopped, || {
        attempts += 1;
        match attempts {
            1 => Err(fault()), // Start unavailable so the first Play observes the failure.
            2 => {
                let (dir, owner) = fixture("before-listening");
                directory = Some(dir);
                Ok(owner)
            }
            3 => spawn_fixture(directory.as_ref().unwrap(), "normal"),
            _ => panic!("unexpected extra launch"),
        }
    });
    let driver = async {
        let sender = RETRY.lock().unwrap().as_ref().unwrap().clone();
        for expected in [false, true] {
            let (reply, wait) = tokio::sync::oneshot::channel();
            sender.send(reply).await.unwrap();
            assert_eq!(wait.await.unwrap(), expected);
            assert_eq!(available(), expected);
        }
        stop.send_replace(true);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(biased; supervisor, driver)
    }).await.unwrap();
    assert!(result.is_err()); // Health still records the earlier failure.
    assert_eq!(attempts, 3);
    fs::remove_dir(directory.unwrap()).unwrap();
}

// Only one supervisor may register the process-wide retry sender.
static SUPERVISOR_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "current_thread")]
async fn helper_exit_during_playback_or_pause() {
    use crate::{resident_player::ResidentPlayer, service_config};
    use std::os::unix::fs::DirBuilderExt;

    // The managed-helper setting is process-wide. Exercise the real player,
    // socket authentication and child supervisor in their own test process.
    let Ok(scenario) = std::env::var("DISC_PLAYBACK_HELPER_CHILD") else {
        for scenario in [
            "seek-stop-lost", "stop-lost", "no-stop", "pause-start", "pause-drain", "stop-start",
            "cancel-pause", "drop-pause",
            "seek-wait", "between-data", "before-ack",
            "twice", "stop-wait", "resume", "invalidated", "invalidated-failed", "cancel",
        ] {
            let result = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "managed_audio::tests::helper_exit_during_playback_or_pause", "--nocapture"])
                .env("DISC_PLAYBACK_HELPER_CHILD", scenario).output().unwrap();
            assert!(result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                    "{scenario}: {}", String::from_utf8_lossy(&result.stderr));
        }
        return;
    };

    let dir = PathBuf::from(format!("/dev/shm/disc-paused-helper-{}", std::process::id()));
    for p in [&dir, &dir.join("vault"), &dir.join("scratch")] {
        fs::DirBuilder::new().mode(0o700).create(p).unwrap();
    }
    let socket = dir.join("audio.sock");
    service_config::install(service_config::Settings {
        state_dir: dir.clone(), vault_dir: dir.join("vault"), scratch_dir: dir.join("scratch"),
        audio_socket: socket.clone(), catalog_socket: dir.join("catalog.sock"),
        audio_helper: dir.join("helper"), manage_audio_helper: true,
        discard_audio: false, persistent: true,
    }).ok().unwrap();
    let (stop, stopped) = watch::channel(false);
    let mut launches = 0;
    let session = librespot_core::Session::new(Default::default(), None);
    let (canceller, mut cancelled) = watch::channel(false);
    let (launching, mut replacement) = watch::channel(false);
    let lost_stop = matches!(scenario.as_str(), "stop-lost" | "seek-stop-lost");
    let streaming = lost_stop || matches!(scenario.as_str(), "between-data" | "before-ack" | "twice"
        | "stop-wait" | "seek-wait" | "pause-start" | "pause-drain" | "stop-start" | "no-stop"
        | "cancel-pause" | "drop-pause");
    let supervisor = supervise_helper(stopped, || {
        launches += 1;
        if streaming {
            if launches == 2 { launching.send_replace(true); }
            return spawn_fixture(&dir, match (scenario.as_str(), launches) {
                ("before-ack", 1) => "before-ack",
                ("stop-wait", 2) => "silent",
                ("seek-wait", 2) => "seek-wait",
                ("no-stop" | "stop-lost" | "seek-stop-lost", 2) => "no-stop",
                ("pause-start" | "stop-start" | "cancel-pause" | "drop-pause", 2) => "start-wait",
                ("pause-drain", 2) => "start-drain",
                (_, 1) | ("twice", 2) => "between-data",
                _ => "pcm",
            });
        }
        if launches == 2 && scenario.starts_with("invalidated") {
            session.shutdown();
            if scenario == "invalidated-failed" { return Err(fault()); }
            return spawn_fixture(&dir, "normal");
        }
        if launches == 2 && scenario == "cancel" {
            canceller.send_replace(true);
            return spawn_fixture(&dir, "normal");
        }
        spawn_fixture(&dir, if launches == 1 { "exit-on-pause" } else { "pcm" })
    });
    let drive = async {
        let mut cancel: crate::Cancellation = Box::pin(std::future::pending());
        ensure_available().await.ok().unwrap();
        let mut player = ResidentPlayer::new_helper_fixture(session.clone(), socket.clone()).ok().unwrap();
        let source = (scenario == "seek-stop-lost").then(librespot_playback::player::FixtureSeekSource::default);
        player.enqueue_strict_ogg_source_fixture(
            crate::strict_ogg_fixtures::raw_encoded(), None, false, 0, false, source.clone(),
        )
            .ok().unwrap().await.unwrap().unwrap();
        let view = || player.handle().snapshot().ok().unwrap();
        while view().pcm_samples < 8192 {
            assert!(!view().failed);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if streaming {
            let playing = view();
            assert_eq!(playing.phase, "playing");
            if scenario == "no-stop" || lost_stop {
                replacement.changed().await.unwrap();
                let samples = view().pcm_samples;
                while view().pcm_samples == samples {
                    assert!(!view().failed);
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                // The replacement started, then closed before its STOP ACK.
                // This must fail the request without terminating the service.
                if let Some(source) = &source {
                    source.throttle(60_000);
                    // A priority Stop takes ownership from the in-flight seek.
                    tokio::select! {
                        _ = player.seek(playing.generation, 2900, &mut cancel) => panic!("seek ended early"),
                        _ = tokio::time::sleep(Duration::from_millis(100)) => (),
                    }
                    assert!(view().control_pending && !view().failed);
                }
                if lost_stop {
                    assert!(player.stop(&mut cancel).await.is_err());
                } else {
                    assert!(player.pause(&mut cancel).await.is_err());
                }
                assert!(view().failed && !session.is_invalid());
                let end = loop {
                    let end = player.handle().completion_snapshot().ok().unwrap();
                    if end.terminal_observed { break end; }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                };
                assert!(end.failed && end.generation == playing.generation);
                assert_eq!(end.reason, "sink_stop_failure");
                assert!(!end.helper_stop_ack && !end.sink_stop_ack);
                if lost_stop {
                    crate::enrollment::audio_containment::verify_failed_stop_logout(player).await;
                    if let Some(source) = source { assert!(source.cancelled()); }
                    assert!(!session.is_invalid());
                    stop.send_replace(true);
                    return;
                }
            } else if scenario == "seek-wait" {
                replacement.changed().await.unwrap();
                let samples = view().pcm_samples;
                // Hold the new helper before LISTENING until Seek is admitted.
                // Its first command after START must be FLUSH, never old DATA.
                let (seek, ()) = tokio::join!(biased;
                    player.seek(playing.generation, 1500, &mut cancel),
                    async {
                        assert!(view().control_pending);
                        fs::write(dir.join("audio.sock.seek"), []).unwrap();
                    }
                );
                assert!(seek.is_ok(), "a seek during replacement must not lose the stream");
                while view().pcm_samples == samples {
                    assert!(!view().failed);
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert_eq!(view().generation, playing.generation);
                assert_eq!(view().phase, "playing");
                assert!(view().position_ms.abs_diff(1500) < 250);
                player.pause(&mut cancel).await.ok().unwrap();
            } else if matches!(scenario.as_str(), "stop-wait" | "pause-start" | "pause-drain" | "stop-start"
                | "cancel-pause" | "drop-pause") {
                replacement.changed().await.unwrap();
                if scenario != "stop-wait" {
                    while !dir.join("audio.sock.starting").exists() {
                        assert!(!view().failed);
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
                let samples = view().pcm_samples;
                if matches!(scenario.as_str(), "cancel-pause" | "drop-pause") {
                    if scenario == "cancel-pause" {
                        let mut ready: crate::Cancellation = Box::pin(async { Ok(()) });
                        assert!(player.pause(&mut ready).await.is_err());
                    } else {
                        tokio::select! { biased;
                            _ = player.pause(&mut cancel) => panic!("held START succeeded"),
                            _ = std::future::ready(()) => (),
                        }
                    }
                    tokio::time::timeout(Duration::from_millis(350), async {
                        while !dir.join("audio.sock.start-closed").exists() {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    }).await.expect("cancelling Pause must close START before closing the player");
                    let _ = player.close().await;
                    stop.send_replace(true);
                    return;
                }
                let pause = scenario.starts_with("pause-");
                tokio::time::timeout(Duration::from_secs(1), async {
                    if scenario == "pause-drain" {
                        // Poll Pause before allowing the replacement START to finish.
                        let (result, ()) = tokio::join!(biased; player.pause(&mut cancel), async {
                            fs::write(dir.join("audio.sock.allow-start"), []).unwrap();
                        });
                        return result;
                    }
                    if pause { player.pause(&mut cancel).await } else { player.stop(&mut cancel).await }
                }).await.unwrap().ok().unwrap();
                if scenario == "pause-drain" {
                    assert!(dir.join("audio.sock.stopped").exists());
                }
                assert_eq!(view().phase, if pause { "paused" } else { "stopped" });
                assert!(!view().failed);
                assert_eq!(view().pcm_samples, samples);
                if scenario == "pause-drain" {
                    player.resume(&mut cancel).await.ok().unwrap();
                    assert_eq!(view().generation, playing.generation);
                    while view().pcm_samples == samples {
                        assert!(!view().failed);
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    player.pause(&mut cancel).await.ok().unwrap();
                    assert_eq!(view().phase, "paused");
                }
            } else {
                while !view().failed && view().phase != "stopped" {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                if scenario == "between-data" {
                    assert_eq!(view().phase, "stopped");
                    let end = player.handle().completion_snapshot().ok().unwrap();
                    assert!(end.sink_stop_ack && end.helper_stop_ack && !end.failed);
                    assert_eq!(end.reason, "decoder_exhausted");
                    assert_eq!(view().pcm_samples, crate::strict_ogg_fixtures::RAW_FRAMES * 2);
                    assert_eq!(view().generation, playing.generation);
                    assert!(available() && !session.is_invalid());
                } else {
                    assert!(view().failed);
                    assert_eq!(view().failure, Some("helper"));
                }
            }
            let _ = player.close().await;
            stop.send_replace(true);
            return;
        }
        player.pause(&mut cancel).await.ok().unwrap();
        let paused = view();
        assert_eq!(paused.phase, "paused");
        while available() || socket.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut interrupted: crate::Cancellation = Box::pin(std::future::ready(Ok(())));
        assert_eq!(player.resume(&mut interrupted).await.err().unwrap().phase, "audio_retry");
        assert_eq!(view().phase, "paused");
        assert!(!view().control_pending && !available());
        cancel = Box::pin(async move {
            cancelled.changed().await.unwrap();
            Ok(())
        });
        let result = player.resume(&mut cancel).await;
        if scenario != "resume" {
            let error = result.err().unwrap();
            let invalid = scenario.starts_with("invalidated");
            assert_eq!((error.phase, error.kind), (if invalid { "session_invalidated" } else { "audio_retry" }, 1));
            assert_eq!(view().phase, "paused");
            assert!(!view().control_pending && !view().failed);
            assert_eq!(view().pcm_samples, paused.pcm_samples);
            if invalid { let _ = player.close_invalidated().await; }
            else { assert!(player.close().await.is_ok()); }
            stop.send_replace(true);
            return;
        }
        assert!(result.is_ok(), "resume lost the retired helper");
        let resumed = view();
        assert_eq!(resumed.generation, paused.generation);
        assert_eq!(resumed.phase, "playing");
        while view().pcm_samples <= paused.pcm_samples {
            assert!(!view().failed);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(available() && !session.is_invalid());
        player.pause(&mut cancel).await.ok().unwrap();
        assert!(player.close().await.is_ok());
        stop.send_replace(true);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(12), async {
        tokio::join!(biased; supervisor, drive)
    }).await.unwrap();
    assert!(result.is_err(), "the initial helper failure remains visible at shutdown");
    assert_eq!(launches, if scenario == "before-ack" { 1 } else { 2 });
    assert!(!socket.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn recheck_published_helper_before_play() {
    let _serial = SUPERVISOR_TEST.lock().await;
    let (stop, stopped) = watch::channel(false);
    let (directory, first) = fixture("normal");
    let mut first = Some(first);
    let supervisor = supervise_helper(stopped, || match first.take() {
        Some(owner) => Ok(owner),
        None => spawn_fixture(&directory, "normal"),
    });
    let drive = async {
        let sender = RETRY.lock().unwrap().as_ref().unwrap().clone();
        request_helper(&sender).await.ok().unwrap();
        let original = ready_helper().unwrap();
        // Hold the single runtime thread until this private child has closed
        // its listener. The ready marker is stale when Play enters the queue.
        assert_eq!(unsafe { libc::kill(original.pid as i32, libc::SIGTERM) }, 0);
        let until = Instant::now() + Duration::from_secs(2);
        while directory.join("audio.sock").exists() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(available());
        assert!(request_helper(&sender).await.is_ok());
        assert!(!Arc::ptr_eq(&ready_helper().unwrap(), &original));
        stop.send_replace(true);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(biased; supervisor, drive)
    }).await.unwrap();
    assert!(result.is_err());
    fs::remove_dir(directory).unwrap();
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn cancelled_play_does_not_restart_helper_after_backoff() {
    check_cancelled_retry(false).await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn fresh_play_replaces_cancelled_retry_but_respects_backoff() {
    check_cancelled_retry(true).await;
}

async fn check_cancelled_retry(play_again: bool) {
    let _serial = SUPERVISOR_TEST.lock().await;
    let (stop, stopped) = watch::channel(false);
    let (attempt, mut attempts) = tokio::sync::mpsc::unbounded_channel();
    let supervisor = supervise_helper(stopped, || {
        attempt.send(tokio::time::Instant::now()).unwrap();
        Err(fault())
    });
    let driver = async {
        attempts.recv().await.unwrap(); // Initial startup failed.
        let sender = RETRY.lock().unwrap().as_ref().unwrap().clone();
        let (reply, wait) = tokio::sync::oneshot::channel();
        sender.send(reply).await.unwrap();
        let failed_at = attempts.recv().await.unwrap(); // First retry failed.

        // A live waiter still owns its retry slot.
        let (reply, duplicate) = tokio::sync::oneshot::channel();
        sender.send(reply).await.unwrap();
        assert!(!duplicate.await.unwrap());
        drop(wait);
        if play_again {
            let (reply, mut next) = tokio::sync::oneshot::channel();
            sender.send(reply).await.unwrap();
            assert!(tokio::time::timeout(Duration::from_millis(500), &mut next).await.is_err(),
                    "fresh Play rejected by the abandoned request");
            let delay = attempts.recv().await.unwrap().duration_since(failed_at);
            assert!((Duration::from_secs(1)..Duration::from_millis(1500)).contains(&delay));
            stop.send_replace(true);
            assert!(!next.await.unwrap());
        } else {
            tokio::time::sleep(Duration::from_secs(5)).await;
            assert!(attempts.is_empty(), "retry ran after cancellation");
            stop.send_replace(true);
        }
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(supervisor, driver)
    }).await.unwrap();
    assert!(result.is_err());
}

#[tokio::test(flavor="current_thread")]
async fn audio_containment_spawn_failures_retry_with_backoff_and_allow_a_later_request() {
    let _serial = SUPERVISOR_TEST.lock().await;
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

#[tokio::test(flavor = "current_thread")]
async fn helper_bursts_yield_and_resume_without_a_new_readiness_edge() {
    use std::io::Seek;
    let (directory, mut owner) = fixture("normal");
    while !owner.ready {
        owner.poll().unwrap();
        if !owner.ready {
            owner.activity(owner.deadline).await;
        }
    }

    // Finite, always-readable inputs stand in for a continuously refilled
    // pipe. File offsets let us inspect progress without consuming any data.
    let out = directory.join("reports");
    let err = directory.join("errors");
    let line = b"{\"state\":2,\"kind\":0,\"entropy_ready\":true,\"cleanup_confirmed\":false}\n";
    fs::write(&out, line.repeat(1600)).unwrap();
    fs::write(&err, [b'x'; 96 * 1024]).unwrap();
    let mut reports = File::open(&out).unwrap();
    let mut errors = File::open(&err).unwrap();
    let stdout = std::mem::replace(
        &mut owner.output,
        ChildStdout::from(OwnedFd::from(reports.try_clone().unwrap())),
    );
    let stderr = std::mem::replace(
        &mut owner.errors,
        ChildStderr::from(OwnedFd::from(errors.try_clone().unwrap())),
    );
    owner.drain(true).unwrap();
    for offset in [
        reports.stream_position().unwrap(),
        errors.stream_position().unwrap(),
    ] {
        assert!(
            (1..=32 * 1024).contains(&offset),
            "stream consumed {offset} bytes in one turn"
        );
    }
    assert!(
        !owner.line.is_empty(),
        "expected a report split across turns"
    );
    // The real watched pipes are idle. A budget yield must schedule its own
    // continuation instead of waiting for another write or a health audit.
    tokio::select! {
        biased;
        _ = owner.activity(Instant::now()) => panic!("expected a cooperative yield"),
        _ = std::future::ready(()) => {}
    }
    for _ in 0..5 {
        if owner.eof == [true; 2] {
            break;
        }
        tokio::time::timeout(
            Duration::from_millis(200),
            owner.activity(Instant::now() + Duration::from_secs(2)),
        )
        .await
        .expect("queued tail stranded");
        owner.drain(true).unwrap();
    }
    assert_eq!(owner.eof, [true; 2]);
    assert!(owner.line.is_empty());
    assert_eq!(
        reports.stream_position().unwrap(),
        fs::metadata(&out).unwrap().len()
    );
    assert_eq!(
        errors.stream_position().unwrap(),
        fs::metadata(&err).unwrap().len()
    );
    owner.output = stdout;
    owner.errors = stderr;
    owner.eof = [false; 2];
    owner.shutdown().await.unwrap();
    drop(owner);
    fs::remove_file(out).unwrap();
    fs::remove_file(err).unwrap();
    fs::remove_dir(directory).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn shutdown_drains_a_large_helper_burst_before_the_final_report() {
    let (directory, mut owner) = fixture("burst");
    while !owner.ready {
        owner.poll().unwrap();
        if !owner.ready {
            owner.activity(owner.deadline).await;
        }
    }
    owner.shutdown().await.unwrap();
    assert!(owner.shutdown_seen);
    assert_eq!(owner.eof, [true; 2]);
    assert!(!owner.forced);
    drop(owner);
    fs::remove_dir(directory).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn immediate_play_after_rejected_start_waits_for_replacement() {
    retry_rejected_start(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn fresh_play_behind_a_cancelled_queued_retry_waits_for_replacement() {
    retry_rejected_start(true).await;
}

async fn retry_rejected_start(cancel_queued: bool) {
    use crate::audio_transport::{IoCancellation, Transport};
    let _serial = SUPERVISOR_TEST.lock().await;
    let (stop, stopped) = watch::channel(false);
    let (directory, first) = fixture("reject-start");
    let mut first = Some(first);
    let mut launches = 0;
    let supervisor = supervise_helper(stopped, || {
        launches += 1;
        match first.take() {
            Some(owner) => Ok(owner),
            None => spawn_fixture(&directory, "normal"),
        }
    });
    let driver = async {
        let sender = RETRY.lock().unwrap().as_ref().unwrap().clone();
        let (reply, wait) = tokio::sync::oneshot::channel();
        sender.send(reply).await.unwrap();
        assert!(wait.await.unwrap());
        let mut transport = Transport::new(directory.join("audio.sock"), IoCancellation::default());
        // No runtime yield between the failed ACK and the next Play.
        let previous = ready_helper().unwrap();
        assert_eq!(transport.start_for(Some(previous.clone())).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(!available(), "failed helper still advertised before the supervisor runs");
        if cancel_queued {
            // Stop cancels the first Play before the supervisor gets to dequeue it.
            {
                let first_play = request_helper(&sender);
                tokio::pin!(first_play);
                tokio::select! { biased;
                    _ = &mut first_play => panic!("unexpected immediate result"),
                    _ = std::future::ready(()) => {}
                }
            }
            assert_eq!(sender.capacity(), 0);
        }
        assert!(request_helper(&sender).await.is_ok(), "fresh Play lost during retirement");
        previous.revoke();
        assert!(available(), "late failure revoked the new helper");
        stop.send_replace(true);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(biased; supervisor, driver)
    }).await.unwrap();
    assert!(result.is_err());
    assert_eq!(launches, 2);
    fs::remove_dir(directory).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn managed_stream_only_reuses_helper_after_stop_ack() {
    use crate::audio_transport::{IoCancellation, STOP, Transport};
    let _serial = SUPERVISOR_TEST.lock().await;
    for drop_stream in [false, true] {
        let (directory, mut owner) = fixture("streams");
        while !owner.ready {
            owner.poll().unwrap();
            if !owner.ready { owner.activity(owner.deadline).await; }
        }
        let mut transport = Transport::new(owner.path.clone(), IoCancellation::default());
        transport.start_for(ready_helper()).unwrap();
        transport.send(STOP, &[]).unwrap();
        assert!(available());
        transport.start_for(ready_helper()).unwrap();
        if drop_stream {
            drop(transport);
        } else {
            assert!(transport.send(STOP, &[]).is_err());
        }
        assert!(!available());
        owner.shutdown().await.unwrap();
        fs::remove_dir(directory).unwrap();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn managed_start_refuses_a_different_process_before_sending_bytes() {
    use crate::audio_transport::{IoCancellation, Transport};
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};
    let _serial = SUPERVISOR_TEST.lock().await;
    let (directory, mut owner) = fixture("normal");
    while !owner.ready {
        owner.poll().unwrap();
        if !owner.ready { owner.activity(owner.deadline).await; }
    }
    let other = directory.join("other.sock");
    let listener = UnixListener::bind(&other).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut transport = Transport::new(other.clone(), IoCancellation::default());
    let err = transport.start_for(ready_helper()).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(listener.accept().unwrap().0.read(&mut [0; 1]).unwrap(), 0);
    assert!(available(), "wrong peer retired the supervised child");
    fs::remove_file(other).unwrap();
    owner.shutdown().await.unwrap();
    fs::remove_dir(directory).unwrap();
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn queued_retry_and_readiness_share_one_deadline() {
    let (sender, mut requests) = tokio::sync::mpsc::channel::<RetryReply>(1);
    let (stale, cancelled) = tokio::sync::oneshot::channel();
    sender.try_send(stale).unwrap();
    drop(cancelled);
    let start = tokio::time::Instant::now();
    let supervisor = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(requests.recv().await.unwrap().is_closed());
        let mut reply = requests.recv().await.unwrap();
        reply.closed().await;
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(7), async {
        tokio::join!(request_helper(&sender), supervisor)
    }).await.expect("retry or cancellation exceeded the shared deadline");
    assert!(result.is_err());
    assert_eq!(start.elapsed(), Duration::from_secs(6));
    assert!(requests.is_empty());
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn stop_while_retry_queue_is_full_leaves_no_request() {
    let (sender, mut requests) = tokio::sync::mpsc::channel::<RetryReply>(1);
    let (first, _waiting) = tokio::sync::oneshot::channel();
    sender.try_send(first).unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(50), request_helper(&sender)).await.is_err());
    assert!(!requests.try_recv().unwrap().is_closed());
    tokio::task::yield_now().await;
    assert!(requests.is_empty());
    assert_eq!(sender.capacity(), 1);
}
