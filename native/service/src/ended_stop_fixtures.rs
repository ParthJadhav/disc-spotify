//! Fabricated native callbacks plus generated PCM through the production wait path.
//! No Session, native Player, network request, account or physical output is created.
use super::*;
use crate::native_player::PacedSink;
use librespot_metadata::artist::ArtistsWithRole;
use librespot_metadata::audio::{AudioFileFormat, AudioFiles, AudioItem, UniqueFields};
use librespot_playback::{audio_backend::Sink, convert::Converter, decoder::AudioPacket};

const NATIVE_ID: u64 = 1;

struct Ended {
    handle: PlaybackHandle,
    sink: PacedSink,
    track: SpotifyUri,
}
impl Ended {
    fn new() -> Result<Self> {
        let handle = PlaybackHandle::new();
        let track = SpotifyUri::from_uri(playback::TRACK).map_err(|_| failure())?;
        let file = FileId([7; 20]);
        {
            let mut model = handle.model.lock().map_err(|_| failure())?;
            let generation = model.controller.request_load(playback::TRACK)
                .map_err(|_| failure())?;
            model.file = Some(file);
            handle.output.begin_epoch(generation).map_err(|_| failure())?;
        }
        handle.on_event(&PlayerEvent::PlayRequestIdChanged { play_request_id: NATIVE_ID });
        handle.on_event(&PlayerEvent::Loading {
            play_request_id: NATIVE_ID, track_id: track.clone(), position_ms: 0,
        });
        let item = AudioItem {
            track_id: track.clone(), uri: playback::TRACK.into(),
            files: AudioFiles([(AudioFileFormat::OGG_VORBIS_160, file)].into_iter().collect()),
            name: "synthetic".into(), covers: vec![], language: vec![],
            duration_ms: 60000, is_explicit: false, availability: Ok(()), alternatives: None,
            unique_fields: UniqueFields::Track {
                artists: ArtistsWithRole(vec![]), album: "synthetic".into(),
                album_artists: vec![], popularity: 0, number: 1, disc_number: 1,
            },
        };
        handle.on_event(&PlayerEvent::TrackChanged { audio_item: Box::new(item) });
        handle.on_event(&PlayerEvent::Playing {
            play_request_id: NATIVE_ID, track_id: track.clone(), position_ms: 0,
        });
        let mut sink = PacedSink::new(handle.output.clone());
        sink.start().map_err(|_| failure())?;
        sink.write(AudioPacket::Samples(vec![0.25; 882]), &mut Converter::new(None))
            .map_err(|_| failure())?;
        if handle.snapshot()?.phase != "playing" { return Err(failure()); }
        handle.on_event(&PlayerEvent::EndOfTrack {
            play_request_id: NATIVE_ID, track_id: track.clone(),
        });
        if handle.snapshot()?.phase != "ended" { return Err(failure()); }
        Ok(Self { handle, sink, track })
    }
    fn request_stop(&self) -> Result<()> {
        let mut model = self.handle.model.lock().map_err(|_| failure())?;
        model.controller.request_stop(u64::from(self.handle.ingress.load(Ordering::SeqCst)))
            .map_err(|_| failure())?;
        let output = self.handle.output.snapshot().map_err(|_| failure())?;
        model.baseline_samples = output.0;
        model.baseline_starts = output.4;
        model.baseline_stops = output.5;
        self.handle.output.interrupt().map_err(|_| failure())
    }
    fn stopped_event(&self, native_id: u64) {
        self.handle.on_event(&PlayerEvent::Stopped {
            play_request_id: native_id, track_id: self.track.clone(),
        });
    }
}

fn pending() -> Cancellation { Box::pin(std::future::pending()) }
fn kind(result: &Result<()>, expected: i32) -> bool {
    result.as_ref().err().is_some_and(|e| e.phase == "resident_playback" && e.kind == expected)
}

pub(super) async fn checks() -> Result<(u32, u32)> {
    let mut checks = 0u32;
    let mut cases = 0u32;
    let mut check = |value: bool| -> Result<()> {
        checks = checks.checked_add(1).ok_or_else(failure)?;
        if value { Ok(()) } else { Err(failure()) }
    };

    // Regression: wait is polled while Ended+pendingStop before the delayed callback.
    // Restoring only the old unconditional Ended refusal makes this case fail.
    let mut fixture = Ended::new()?;
    fixture.request_stop()?;
    let view = fixture.handle.snapshot()?;
    check(view.phase == "ended" && view.control_pending && view.sink_running)?;
    let handle = fixture.handle.clone();
    let mut cancel = pending();
    let (result, confirmation) = tokio::join!(
        handle.wait_for("stopped", 1, &mut cancel),
        async {
            tokio::time::sleep(Duration::from_millis(30)).await;
            fixture.sink.stop().map_err(|_| failure())?;
            fixture.stopped_event(NATIVE_ID);
            Ok::<(), Failure>(())
        }
    );
    confirmation?;
    check(result.is_ok())?;
    let view = fixture.handle.snapshot()?;
    check(view.phase == "stopped" && !view.control_pending && !view.failed && !view.sink_running)?;
    check(fixture.handle.output.snapshot().map_err(|_| failure())?.5 == 1)?;
    check(view.pcm_samples == 882 && view.pcm_nonzero == 882)?;
    cases += 1;

    // An old native ID is ignored, not accepted as the pending Stop's completion.
    let mut fixture = Ended::new()?;
    fixture.request_stop()?;
    fixture.sink.stop().map_err(|_| failure())?;
    fixture.stopped_event(0);
    check(fixture.handle.snapshot()?.phase == "ended" && fixture.handle.snapshot()?.control_pending)?;
    let handle = fixture.handle.clone();
    let mut cancel = pending();
    let (result, ()) = tokio::join!(handle.wait_for("stopped", 1, &mut cancel), async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        fixture.stopped_event(NATIVE_ID);
    });
    check(result.is_ok() && fixture.handle.snapshot()?.phase == "stopped")?;
    check(fixture.handle.model.lock().map_err(|_| failure())?.controller.snapshot().counters.stale_events == 1)?;
    cases += 1;

    // Stamp a current-ID callback before the command while retaining the model
    // lock. It must remain stale even when processed after the accepted Stop.
    let mut fixture = Ended::new()?;
    fixture.sink.stop().map_err(|_| failure())?;
    let mut model = fixture.handle.model.lock().map_err(|_| failure())?;
    let before = fixture.handle.ingress.load(Ordering::SeqCst);
    let callback = fixture.handle.clone();
    let track = fixture.track.clone();
    let thread = std::thread::spawn(move || {
        callback.on_event(&PlayerEvent::Stopped { play_request_id: NATIVE_ID, track_id: track });
    });
    let deadline = Instant::now() + Duration::from_secs(1);
    while fixture.handle.ingress.load(Ordering::SeqCst) == before && Instant::now() < deadline {
        std::thread::yield_now();
    }
    let stamped = fixture.handle.ingress.load(Ordering::SeqCst) > before;
    let request = if stamped {
        model.controller.request_stop(u64::from(fixture.handle.ingress.load(Ordering::SeqCst)))
            .map_err(|_| failure())
    } else { Err(failure()) };
    drop(model);
    thread.join().map_err(|_| failure())?;
    request?;
    check(stamped && fixture.handle.snapshot()?.phase == "ended" && fixture.handle.snapshot()?.control_pending)?;
    let handle = fixture.handle.clone();
    let mut cancel = pending();
    let (result, ()) = tokio::join!(handle.wait_for("stopped", 1, &mut cancel), async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        fixture.stopped_event(NATIVE_ID);
    });
    check(result.is_ok() && fixture.handle.snapshot()?.phase == "stopped")?;
    cases += 1;

    // Missing Stop command cannot acquire permission to wait from Ended alone.
    let fixture = Ended::new()?;
    let mut cancel = pending();
    check(kind(&fixture.handle.wait_for("stopped", 1, &mut cancel).await, 9))?;
    check(fixture.handle.snapshot()?.failed)?;
    cases += 1;

    // Unconfirmed sink.stop cannot be replaced by a correctly identified callback.
    let fixture = Ended::new()?;
    fixture.request_stop()?;
    fixture.stopped_event(NATIVE_ID);
    let mut cancel = pending();
    check(kind(&fixture.handle.wait_for("stopped", 1, &mut cancel).await, 9))?;
    check(fixture.handle.snapshot()?.failed)?;
    cases += 1;

    // Future/unknown native ID and a current ID with wrong URI both fail closed.
    for wrong_track in [false, true] {
        let mut fixture = Ended::new()?;
        fixture.request_stop()?;
        fixture.sink.stop().map_err(|_| failure())?;
        if wrong_track {
            let other = SpotifyUri::from_uri("spotify:track:4cOdK2wGLETKBW3PvgPWqT")
                .map_err(|_| failure())?;
            fixture.handle.on_event(&PlayerEvent::Stopped {
                play_request_id: NATIVE_ID, track_id: other,
            });
        } else { fixture.stopped_event(NATIVE_ID + 1); }
        let mut cancel = pending();
        check(kind(&fixture.handle.wait_for("stopped", 1, &mut cancel).await, 9))?;
        check(fixture.handle.snapshot()?.failed)?;
        cases += 1;
    }

    // Ended never becomes success for Load/Resume(Playing) or Pause(Paused).
    for target in ["playing", "paused"] {
        let fixture = Ended::new()?;
        fixture.request_stop()?;
        let mut cancel = pending();
        check(kind(&fixture.handle.wait_for(target, 1, &mut cancel).await, 9))?;
        check(fixture.handle.snapshot()?.failed)?;
        cases += 1;
    }
    let fixture = Ended::new()?;
    {
        let mut model = fixture.handle.model.lock().map_err(|_| failure())?;
        let fence = u64::from(fixture.handle.ingress.load(Ordering::SeqCst));
        check(model.controller.request_load(playback::TRACK).is_err())?;
        check(model.controller.request_pause(fence).is_err())?;
        check(model.controller.request_resume(fence).is_err())?;
    }
    cases += 1;

    // An accepted Stop with no matching completion keeps the original bounded expiry.
    let fixture = Ended::new()?;
    fixture.request_stop()?;
    let mut cancel = pending();
    check(kind(&fixture.handle.wait_for("stopped", 0, &mut cancel).await, 4))?;
    check(fixture.handle.snapshot()?.failed)?;
    cases += 1;

    // Cancellation happens after the actual waiter has first polled Ended+pendingStop.
    let fixture = Ended::new()?;
    fixture.request_stop()?;
    let mut cancel: Cancellation = Box::pin(async {
        tokio::time::sleep(Duration::from_millis(15)).await;
        Ok(())
    });
    check(kind(&fixture.handle.wait_for("stopped", 1, &mut cancel).await, 1))?;
    check(fixture.handle.snapshot()?.failed)?;
    check(fixture.handle.model.lock().map_err(|_| failure())?.controller.snapshot().counters.stops_confirmed == 0)?;
    cases += 1;

    // A stale completion without any newer callback must expire, never succeed.
    let mut fixture = Ended::new()?;
    fixture.request_stop()?;
    fixture.sink.stop().map_err(|_| failure())?;
    fixture.stopped_event(0);
    let mut cancel = pending();
    check(kind(&fixture.handle.wait_for("stopped", 0, &mut cancel).await, 4))?;
    check(fixture.handle.snapshot()?.failed)?;
    cases += 1;

    // Legitimate previously stopped sink needs no manufactured second stop count.
    let mut fixture = Ended::new()?;
    fixture.sink.stop().map_err(|_| failure())?;
    fixture.request_stop()?;
    fixture.stopped_event(NATIVE_ID);
    let mut cancel = pending();
    check(fixture.handle.wait_for("stopped", 1, &mut cancel).await.is_ok())?;
    check(fixture.handle.output.snapshot().map_err(|_| failure())?.5 == 1)?;
    cases += 1;

    // Closing does not masquerade as a pending Stop from Ended.
    let fixture = Ended::new()?;
    fixture.handle.model.lock().map_err(|_| failure())?.controller.request_close()
        .map_err(|_| failure())?;
    let mut cancel = pending();
    check(kind(&fixture.handle.wait_for("stopped", 1, &mut cancel).await, 9))?;
    check(fixture.handle.snapshot()?.failed)?;
    cases += 1;

    // Failed and Closed remain terminal; the Ended exception cannot admit either.
    for closed in [false, true] {
        let mut fixture = Ended::new()?;
        fixture.request_stop()?;
        if closed {
            fixture.sink.stop().map_err(|_| failure())?;
            let mut model = fixture.handle.model.lock().map_err(|_| failure())?;
            model.controller.request_close().map_err(|_| failure())?;
            // A fabricated join exercises the pure terminal guard only: this
            // fixture never creates a Player and does not claim its actual join.
            model.controller.confirm_player_join().map_err(|_| failure())?;
        } else {
            fixture.handle.on_event(&PlayerEvent::Unavailable {
                play_request_id: NATIVE_ID, track_id: fixture.track.clone(),
            });
        }
        let mut cancel = pending();
        check(kind(&fixture.handle.wait_for("stopped", 1, &mut cancel).await, 9))?;
        check(fixture.handle.snapshot()?.failed)?;
        cases += 1;
    }

    Ok((checks, cases))
}
