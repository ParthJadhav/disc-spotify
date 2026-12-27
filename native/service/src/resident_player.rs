//! Retained native Player. Commands enqueue under the callback fence; output is independent.
use crate::controller::{Controller, NativeEvent, Observation, Phase};
use crate::native_player::{ClosingOwner, NativeOwner, PcmState};
use crate::{Cancellation, Failure, Result, bounded, playback};
use librespot_core::{FileId, Session, SpotifyUri};
use librespot_playback::player::{PlayerEvent, TerminalReason};
#[cfg(any(test, feature = "qualification"))]
use librespot_playback::player::FixtureDecoderStep;
use librespot_playback::decoder::DecoderStructuralEvidence;
use serde::Serialize;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Serialize)]
pub struct PlaybackView {
    pub phase: &'static str,
    pub generation: u64,
    pub pcm_samples: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u32>,
    pub pcm_nonzero: u64,
    pub sink_running: bool,
    pub failed: bool,
    #[serde(skip)]
    pub failure: Option<&'static str>,
    pub control_pending: bool,
    pub load_pending: bool,
    pub join_complete: bool,
}
impl Default for PlaybackView {
    fn default() -> Self {
        Self {
            phase: "idle",
            generation: 0,
            pcm_samples: 0,
            position_ms: 0,
            duration_ms: None,
            pcm_nonzero: 0,
            sink_running: false,
            failed: false,
            failure: None,
            control_pending: false,
            load_pending: false,
            join_complete: false,
        }
    }
}
// 352-frame helper packetizer carry (<8ms) + configured 7056x2 PCM ring (320ms).
// This is a nominal downstream compensation, not a receiver/DAC clock measurement.
const DOWNSTREAM_FRAMES:u64=352+7056*2;
fn audible_position(samples:u64,duration:Option<u32>)->u64 {
    let ms=(samples/2).saturating_sub(DOWNSTREAM_FRAMES).saturating_mul(1000)/44_100;
    duration.map_or(ms,|duration|ms.min(duration as u64))
}
fn rebased_position(samples:u64,baseline:u64,base:u64,duration:Option<u32>)->u64 {
    let position=base.saturating_add(audible_position(samples.saturating_sub(baseline),None));
    duration.map_or(position,|d|position.min(d as u64))
}

// Below the strict reader's 60-second replay guard, with room to acknowledge Stop.
// Use Tokio's monotonic clock so policy boundaries can be tested without wall sleeps.
struct SeekWatchdog {
    started: tokio::time::Instant,
    progressed: tokio::time::Instant,
    bytes: Option<u32>,
}
impl SeekWatchdog {
    fn new(bytes: Option<u32>) -> Self {
        let now=tokio::time::Instant::now();
        Self {started:now,progressed:now,bytes}
    }
    fn expired(&mut self,bytes:Option<u32>)->bool {
        let now=tokio::time::Instant::now();
        if bytes!=self.bytes {self.bytes=bytes;self.progressed=now;}
        now.duration_since(self.started)>=Duration::from_secs(55)
            || now.duration_since(self.progressed)>=Duration::from_secs(5)
    }
}
/// Separate read-only evidence. Decoder exhaustion does not certify container integrity.
#[derive(Clone,Copy,Serialize)]
pub struct CompletionView {
    pub generation:u64,
    pub reason:&'static str,
    pub terminal_observed:bool,
    pub decoder_integrity_verified:bool,
    pub sink_stop_ack:bool,
    pub helper_stop_ack:bool,
    pub failed:bool,
    pub pcm_samples:u64,
    pub pcm_nonzero:u64,
}
impl Default for CompletionView {
    fn default()->Self {
        Self {generation:0,reason:"none",terminal_observed:false,decoder_integrity_verified:false,
            sink_stop_ack:false,helper_stop_ack:false,failed:false,pcm_samples:0,pcm_nonzero:0}
    }
}
fn terminal_reason(reason:TerminalReason)->&'static str {
    match reason {
        TerminalReason::DecoderExhausted=>"decoder_exhausted",
        TerminalReason::ReadFailure=>"read_failure",
        TerminalReason::DecodeFailure=>"decode_failure",
        TerminalReason::SampleFailure=>"sample_failure",
        TerminalReason::ExplicitSkip=>"explicit_skip",
        TerminalReason::SinkFailure=>"sink_failure",
        TerminalReason::SinkStopFailure=>"sink_stop_failure",
    }
}

struct Model {
    controller: Controller,
    file: Option<FileId>,
    baseline_samples: u64,
    baseline_starts: u64,
    baseline_stops: u64,
    baseline_helper_stops:u64,
    completion:CompletionView,
    structural_evidence:Option<DecoderStructuralEvidence>,
    pause_settled_by_terminal:bool,
    duration_ms:Option<u32>,
    track: String,
    native_id: Option<u64>,
    seek_pending: Option<u64>,
    seek_completed: bool,
    restore_paused: bool,
    position_base: u64,
    position_samples: u64,
    failed: bool,
    failure: Option<&'static str>,
    failure_latched: bool,
    callbacks: u64,
}
#[cfg(any(test, feature = "qualification"))]
struct FixtureTerminalGate {
    stamped:tokio::sync::oneshot::Sender<()>,
    release:std::sync::mpsc::Receiver<()>,
}
#[derive(Clone)]
pub struct PlaybackHandle {
    model: Arc<Mutex<Model>>,
    ingress: Arc<AtomicU32>,
    #[cfg(any(test, feature = "qualification"))]
    fixture_terminal_gate:Arc<Mutex<Option<FixtureTerminalGate>>>,
    output: PcmState,
    session: Option<Session>,
}
fn failure() -> Failure {
    Failure::new("resident_playback", 9)
}
fn phase_name(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "idle",
        Phase::Loading => "loading",
        Phase::Playing => "playing",
        Phase::Paused => "paused",
        Phase::Stopping => "stopping",
        Phase::Stopped => "stopped",
        Phase::Ended => "ended",
        Phase::Failed => "failed",
        Phase::Closing => "closing",
        Phase::Closed => "closed",
    }
}
impl PlaybackHandle {
    fn new() -> Self {
        Self {
            model: Arc::new(Mutex::new(Model {
                controller: if crate::service_config::settings().is_some_and(|s| s.persistent) {
                    Controller::persistent()
                } else {
                    Controller::new()
                },
                file: None,
                baseline_samples: 0,
                baseline_starts: 0,
                baseline_stops: 0,
                baseline_helper_stops:0,
                completion:CompletionView::default(),
                structural_evidence:None,
                pause_settled_by_terminal:false,
                duration_ms:None,
                track:String::new(), native_id:None, seek_pending:None, seek_completed:false,restore_paused:false,
                position_base:0, position_samples:0,
                failed: false,
                failure: None,
                failure_latched: false,
                callbacks: 0,
            })),
            ingress: Arc::new(AtomicU32::new(0)),
            #[cfg(any(test, feature = "qualification"))]
            fixture_terminal_gate:Arc::new(Mutex::new(None)),
            output: PcmState::new(),
            session: None,
        }
    }
    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<()> { self.output.subscribe() }
    pub fn current_track(&self)->Result<String> {Ok(self.model.lock().map_err(|_|failure())?.track.clone())}
    pub fn completion_snapshot(&self)->Result<CompletionView> {
        Ok(self.model.lock().map_err(|_|failure())?.completion)
    }
    /// Typed internal evidence; default INFO/STATUS and completion serialization stay unchanged.
    #[cfg(any(test, feature = "qualification"))]
    pub fn structural_snapshot(&self)->Result<Option<DecoderStructuralEvidence>> {
        Ok(self.model.lock().map_err(|_|failure())?.structural_evidence)
    }
    pub fn snapshot(&self) -> Result<PlaybackView> {
        self.observation().map(|(view, _, _)| view)
    }
    // Keep the wait predicate and pending Stop from one controller-lock epoch.
    // A callback may otherwise clear pending Stop between two separate snapshots.
    fn observation(&self) -> Result<(PlaybackView, bool, bool)> {
        let mut model = self.model.lock().map_err(|_| failure())?;
        let output = self.output.snapshot().map_err(|_| failure())?;
        if output.3 {
            model.failed = true;
        }
        let before = model.controller.snapshot();
        if !model.failed && before.playing_candidate {
            let started = output.2 && output.4 > model.baseline_starts;
            let pcm = output.0 > model.baseline_samples;
            if model
                .controller
                .observe_output(before.generation, started, pcm)
                .is_err()
            {
                model.failed = true;
            }
        }
        let observed = model.controller.snapshot();
        Ok((PlaybackView {
            phase: if model.failed && observed.phase != Phase::Closed {
                "failed"
            } else {
                phase_name(observed.phase)
            },
            generation: observed.generation,
            pcm_samples: output.0,
            position_ms:rebased_position(output.0,model.position_samples,model.position_base,model.duration_ms),
            duration_ms:model.duration_ms,
            pcm_nonzero: output.1,
            sink_running: output.2,
            failed: model.failed || observed.phase == Phase::Failed,
            failure: self.output.failure_reason().or(model.failure).or_else(||self.session.as_ref().filter(|s|s.is_invalid()).map(|_|"network")),
            control_pending: observed.control_pending || observed.closing_requested || model.seek_pending.is_some(),
            load_pending: observed.load_pending,
            join_complete: observed.phase == Phase::Closed,
        }, observed.stop_pending, model.pause_settled_by_terminal))
    }
    async fn wait_for(
        &self,
        phase: &'static str,
        seconds: u64,
        cancellation: &mut Cancellation,
    ) -> Result<()> {
        let handle = self.clone();
        let mut changed = self.subscribe();
        let draining = if phase == "paused" { self.output.pausing_start() } else { None };
        let wait = bounded(
            "resident_playback",
            seconds,
            async move {
                loop {
                    let (state, stop_pending, terminal_pause) = handle.observation()?;
                    // Ended is not success. Only an already accepted Stop may wait
                    // for its fenced native callback and confirmed sink shutdown.
                    let ended_stop_pending = phase == "stopped" && stop_pending;
                    if state.failed
                        || matches!(state.phase, "failed" | "closed")
                        || (state.phase == "ended" && !ended_stop_pending)
                    {
                        return Err(failure());
                    }
                    if !state.control_pending && (state.phase == phase
                        || (phase == "paused" && state.phase == "stopped" && terminal_pause)) {
                        return Ok(());
                    }
                    changed.changed().await.map_err(|_| failure())?;
                }
            },
            cancellation,
        );
        tokio::pin!(wait);
        // Interrupting SETUP can leave the receiver unavailable for Resume.
        // Allow a short grace only for a replacement already in START. Keep
        // the original control deadline and still interrupt a stuck peer.
        let mut result = if let Some(interrupt) = draining {
            match tokio::time::timeout(Duration::from_millis(400), &mut wait).await {
                Ok(result) => result,
                Err(_) => {
                    self.output.cancel_paused_start(interrupt);
                    wait.await
                }
            }
        } else { wait.await };
        if result.is_err() {
            if self.session.as_ref().is_some_and(Session::is_invalid) {
                result=Err(Failure::new("session_invalidated",1));
            }
            self.latch_failure();
        }
        result
    }
    pub(crate) fn failure_reason(&self,reason:&'static str) {
        if let Ok(mut model)=self.model.lock(){model.failure.get_or_insert(reason);}
    }
    pub(crate) fn latch_failure(&self) {
        let first = {
            let mut model = self.model.lock().unwrap_or_else(|e| e.into_inner());
            model.failed = true;
            !std::mem::replace(&mut model.failure_latched, true)
        };
        // Failure is terminal for this Player epoch. Cancel a pacing wait immediately.
        // Failure cancels packet admission; it does not prove the sink stopped.
        // Actual retirement still closes and positively joins the Player.
        // A terminal output fence survives a late seek ACK or Resume. Normal
        // Pause/Stop still use interrupt(), which is intentionally reversible.
        let _ = self.output.latch_failure();
        // refresh() also observes failures set by callbacks/sink snapshots.
        // Publish once, or its queue watcher wakes itself forever.
        if first { self.output.notify(); }
    }
    fn on_event(&self, event: &PlayerEvent) {
        struct Changed<'a>(&'a PcmState);
        impl Drop for Changed<'_> { fn drop(&mut self) { self.0.notify(); } }
        let _changed = Changed(&self.output);
        // Native callback FIFO is serial. Stamp BEFORE acquiring the same mutex used by commands.
        let sequence = match self
            .ingress
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| v.checked_add(1))
        {
            Ok(previous) => u64::from(previous) + 1,
            Err(_) => {
                self.latch_failure();
                return;
            }
        };
        // Fixture-only deterministic ordering seam: the public constructor is
        // host-guarded and production IPC has no route to install this gate.
        #[cfg(any(test, feature = "qualification"))]
        if matches!(event,PlayerEvent::TrackTerminated {..}) {
            let gate=self.fixture_terminal_gate.lock().ok().and_then(|mut held|held.take());
            if let Some(gate)=gate {
                if crate::host_only(true).is_err() || gate.stamped.send(()).is_err()
                    || gate.release.recv_timeout(Duration::from_secs(2)).is_err() {
                    self.latch_failure();
                }
            }
        }
        let Ok(mut model) = self.model.lock() else {
            let _ = self.output.closing();
            return;
        };
        let Some(callbacks) = model.callbacks.checked_add(1) else {
            model.failed = true;
            return;
        };
        model.callbacks = callbacks;
        if let PlayerEvent::TrackTerminated {play_request_id,track_id,reason,sink_stopped,structural_evidence}=event {
            let before=model.controller.snapshot();
            if before.closing_requested || before.phase==Phase::Closed {return;}
            let Ok(track)=track_id.to_uri() else {model.failed=true;return;};
            let Ok(output)=self.output.snapshot() else {model.failed=true;return;};
            let Ok(helper)=self.output.terminal_status() else {model.failed=true;return;};
            let acknowledged=*sink_stopped && !output.2 && !output.3 && !helper.0;
            let helper_ack=acknowledged && !helper.1 && helper.2>model.baseline_helper_stops;
            // Exhaustion is factual but cannot certify the port completion without
            // positive admitted PCM and the matching remote helper STOP ACK.
            // Silent admitted PCM is valid: nonzero samples are not required.
            // DecoderExhausted also binds a successful initial restore seek in Player.
            // Its suffix proof does not claim continuous-prefix decoding.
            let structural_complete=structural_evidence.as_ref().is_some_and(|proof|
                proof.complete_for(*play_request_id) || ((model.seek_completed || model.position_base > 0) && proof.exhausted_after_seek_for(*play_request_id)));
            let exhausted=*reason==TerminalReason::DecoderExhausted && structural_complete && helper_ack && output.0>0;
            let public_reason=if *reason==TerminalReason::DecoderExhausted && !structural_complete {"read_failure"}
                else if *reason==TerminalReason::DecoderExhausted && !helper_ack {"sink_stop_failure"}
                else if *reason==TerminalReason::DecoderExhausted && output.0==0 {"no_pcm_output"}
                else {terminal_reason(*reason)};
            let native=if exhausted {NativeEvent::Completed {native_id:*play_request_id,track:&track,sink_stopped:acknowledged}}
                else {NativeEvent::Failed {native_id:*play_request_id,track:&track}};
            match model.controller.observe(sequence,native) {
                Ok(Observation::Applied)=>{
                    // Controls admitted before terminal own their eventual fenced callback;
                    // exhaustion during their cancellation is never certified as natural.
                    if !(exhausted && (before.control_pending || helper.3)) {
                        model.structural_evidence=*structural_evidence;
                        model.completion=CompletionView {generation:before.generation,reason:public_reason,
                            terminal_observed:true,decoder_integrity_verified:false,sink_stop_ack:acknowledged,
                            helper_stop_ack:helper_ack,failed:!exhausted,pcm_samples:output.0,pcm_nonzero:output.1};
                    }
                    if exhausted && before.pause_pending {
                        // Only this positively acknowledged terminal can satisfy a
                        // Pause whose command was queued while native STOP drained.
                        model.pause_settled_by_terminal=true;
                    }
                    if !exhausted {
                        model.failed=true;
                        model.failure=Some(match reason {
                            TerminalReason::ReadFailure=>if self.session.as_ref().is_some_and(Session::is_invalid){"network"}else{"decoder"},
                            TerminalReason::DecodeFailure|TerminalReason::SampleFailure=>"decoder",
                            TerminalReason::SinkFailure|TerminalReason::SinkStopFailure=>"sink",
                            _=>"unknown",
                        });
                    }
                }
                Ok(_)=>{},
                Err(_)=>{model.failed=true;},
            }
            return;
        }
        if model.failed
            || model.controller.snapshot().closing_requested
            || model.controller.snapshot().phase == Phase::Closed
        {
            return;
        }
        let Ok(output) = self.output.snapshot() else {
            model.failed = true;
            return;
        };
        if output.3 {
            model.failed = true;
            return;
        }
        let observed = match event {
            PlayerEvent::PlayRequestIdChanged { play_request_id } => {
                let result=model.controller.expect_native_id(*play_request_id);
                if result.is_ok(){model.native_id=Some(*play_request_id);}result.map(|_|())
            },
            PlayerEvent::Seeked {play_request_id,track_id,position_ms} => {
                let current=model.controller.snapshot();
                // Stop admission and this callback share the model lock. A
                // Seeked already in flight cannot rebase after Stop wins it.
                if !current.stop_pending && model.seek_pending.is_some_and(|fence|sequence>fence) && matches!(current.phase,Phase::Playing|Phase::Paused)
                    && model.native_id==Some(*play_request_id)
                    && track_id.to_uri().ok().as_deref()==Some(model.track.as_str()) {
                    model.position_base=*position_ms as u64;
                    model.position_samples=if output.2 {self.output.seek_baseline().unwrap_or(output.0)}else{output.0};
                    model.seek_pending=None;model.seek_completed=true;
                }
                Ok(())
            },
            PlayerEvent::Loading {
                play_request_id,
                track_id,
                ..
            } => match track_id.to_uri() {
                Ok(track) => model
                    .controller
                    .observe(
                        sequence,
                        NativeEvent::Loading {
                            native_id: *play_request_id,
                            track: &track,
                        },
                    )
                    .map(|_| ()),
                Err(_) => {
                    model.failed = true;
                    return;
                }
            },
            PlayerEvent::TrackChanged { audio_item } => {
                let valid = model.file.is_some()
                    && audio_item.track_id.to_uri().ok().as_deref()
                        == Some(audio_item.uri.as_str())
                    && audio_item.availability.is_ok()
                    && playback::select_file(audio_item) == model.file;
                let applied=model.controller.observe(sequence,NativeEvent::TrackChanged {
                    track:&audio_item.uri,metadata_valid:valid,
                });
                if matches!(applied,Ok(Observation::Applied)) && valid {
                    model.duration_ms=(1..=86_400_000).contains(&audio_item.duration_ms).then_some(audio_item.duration_ms);
                }
                applied.map(|_|())
            }
            PlayerEvent::Playing {
                play_request_id,
                track_id,
                ..
            }
            | PlayerEvent::Paused {
                play_request_id,
                track_id,
                ..
            }
            | PlayerEvent::Stopped {
                play_request_id,
                track_id,
            }
            | PlayerEvent::EndOfTrack {
                play_request_id,
                track_id,
            }
            | PlayerEvent::Unavailable {
                play_request_id,
                track_id,
            }
            | PlayerEvent::AudioKeyUnavailable {
                play_request_id,
                track_id,
            } => {
                let Ok(track) = track_id.to_uri() else {
                    model.failed = true;
                    return;
                };
                let event = match event {
                    PlayerEvent::Playing { .. } => NativeEvent::Playing {
                        native_id: *play_request_id,
                        track: &track,
                    },
                    PlayerEvent::Paused { .. } => NativeEvent::Paused {
                        native_id: *play_request_id,
                        track: &track,
                        sink_stopped: !output.2 && !output.3 && (output.5 > model.baseline_stops
                            || (model.restore_paused && output.0==0 && output.4==model.baseline_starts)),
                    },
                    PlayerEvent::Stopped { .. } => NativeEvent::Stopped {
                        native_id: *play_request_id,
                        track: &track,
                        sink_stopped: !output.2 && !output.3,
                    },
                    PlayerEvent::EndOfTrack { .. } => NativeEvent::Ended {
                        native_id: *play_request_id,
                        track: &track,
                    },
                    _ => NativeEvent::Failed {
                        native_id: *play_request_id,
                        track: &track,
                    },
                };
                let unavailable=matches!(event,NativeEvent::Failed{..});
                let stopped=matches!(event,NativeEvent::Stopped{..});
                let result=model.controller.observe(sequence,event);
                if matches!(result,Ok(Observation::Applied)) && stopped {
                    model.seek_pending=None;
                    model.seek_completed=false;
                }
                if matches!(result,Ok(Observation::Applied)) && unavailable {
                    // Player's legacy Unavailable also covers CDN/decoder-open
                    // errors. Metadata's explicit track_unavailable is classified
                    // at the actor boundary; this lossy event is not that proof.
                    model.failure=Some("unknown");
                }
                result.map(|_| ())
            }
            // Preloads and periodic position notifications do not mutate this adapter.
            _ => Ok(()),
        };
        if observed.is_err() {
            model.failed = true;
        }
        if model.failed {
            drop(model);
            if self.session.as_ref().is_some_and(Session::is_invalid) { let _=self.output.interrupt(); }
            else { let _ = self.output.closing(); }
        }
    }
}

pub struct ResidentPlayer {
    owner: Option<NativeOwner>,
    closing: Option<ClosingOwner>,
    session: Session,
    handle: PlaybackHandle,
}
impl ResidentPlayer {
    #[cfg(any(test, feature = "qualification"))]
    pub fn new(session: Session) -> Self {
        let mut handle = PlaybackHandle::new();
        handle.session = Some(session.clone());
        let owner = NativeOwner::new(session.clone(), handle.output.clone());
        Self::from_owner(session,handle,owner)
    }
    pub fn new_after(session:Session, generation:u64)->Result<Self> {
        let mut handle=PlaybackHandle::new();
        handle.model.lock().map_err(|_|failure())?.controller=
            Controller::fresh_after(generation).map_err(|_|failure())?;
        handle.session=Some(session.clone());
        let owner=NativeOwner::new(session.clone(),handle.output.clone());
        Ok(Self::from_owner(session,handle,owner))
    }
    #[cfg(any(test, feature = "qualification"))]
    pub fn new_helper_fixture(session: Session, path: std::path::PathBuf) -> Result<Self> {
        crate::host_only(true)?;
        let mut handle=PlaybackHandle::new();handle.session=Some(session.clone());
        let owner=NativeOwner::new_helper_fixture(session.clone(),handle.output.clone(),path)?;
        Ok(Self::from_owner(session,handle,owner))
    }
    fn from_owner(session: Session, handle: PlaybackHandle, owner: NativeOwner) -> Self {
        let callback = handle.clone();
        // No owning Player Arc is captured by a callback or returned to the actor/UI.
        if let Ok(player) = owner.player() {
            player.set_event_callback(Some(Box::new(move |event| callback.on_event(event))));
        } else {
            handle.latch_failure();
        }
        Self {
            owner: Some(owner),
            closing: None,
            session,
            handle,
        }
    }
    pub fn handle(&self) -> PlaybackHandle {
        self.handle.clone()
    }
    pub fn is_session_invalid(&self) -> bool {self.session.is_invalid()}
}

#[cfg(any(test, feature = "qualification"))]
impl ResidentPlayer {
    pub fn fixture_start_pcm(&self) -> Result<(PcmState, tokio::sync::oneshot::Receiver<()>)> {
        crate::host_only(true)?;
        self.handle.output.begin_epoch(1).map_err(|_|failure())?;
        let completed = self.owner.as_ref().ok_or_else(failure)?.player().map_err(|_|failure())?
            .fixture_sink_packet(vec![0.25;4096]);
        Ok((self.handle.output.clone(), completed))
    }
    /// Hold exactly one terminal after ingress stamping but before model locking.
    pub fn fixture_hold_terminal_callback(&self)->Result<(tokio::sync::oneshot::Receiver<()>,std::sync::mpsc::Sender<()>)> {
        crate::host_only(true)?;
        let mut gate=self.handle.fixture_terminal_gate.lock().map_err(|_|failure())?;
        if gate.is_some(){return Err(failure());}
        let (stamped,observed)=tokio::sync::oneshot::channel();
        let (release,receive)=std::sync::mpsc::channel();
        *gate=Some(FixtureTerminalGate {stamped,release:receive});
        Ok((observed,release))
    }
    pub fn completion_fixture_stats(&self)->Result<(bool,bool,u64,u64)> {
        crate::host_only(true)?;
        let model=self.handle.model.lock().map_err(|_|failure())?;
        Ok((self.owner.as_ref().is_some_and(NativeOwner::alive_and_sole_owner),
            model.controller.snapshot().quiesced,self.handle.output.recovery_status().map_err(|_|failure())?.2,model.callbacks))
    }
    pub fn enqueue_completion_fixture(&self,steps:Vec<FixtureDecoderStep>)->Result<tokio::sync::oneshot::Receiver<std::result::Result<(),()>>> {
        self.enqueue_completion_fixture_inner(steps,false)
    }
    /// Installs generated input then takes the genuine ended-track Load reuse branch.
    pub fn enqueue_completion_reuse_fixture(&self,steps:Vec<FixtureDecoderStep>)->Result<tokio::sync::oneshot::Receiver<std::result::Result<(),()>>> {
        self.enqueue_completion_fixture_inner(steps,true)
    }
    fn enqueue_completion_fixture_inner(&self,steps:Vec<FixtureDecoderStep>,reuse:bool)->Result<tokio::sync::oneshot::Receiver<std::result::Result<(),()>>> {
        use librespot_metadata::{audio::{AudioFileFormat,AudioFiles,AudioItem,UniqueFields},artist::ArtistsWithRole};
        crate::host_only(true)?;
        let uri=playback::TRACK;
        let track=SpotifyUri::from_uri(uri).map_err(|_|failure())?;
        let file=FileId([7;20]);
        let player=self.owner.as_ref().ok_or_else(failure)?.player().map_err(|_|failure())?;
        let mut model=self.handle.model.lock().map_err(|_|failure())?;
        if model.failed {return Err(failure());}
        let output=self.handle.output.snapshot().map_err(|_|failure())?;
        let generation=model.controller.request_load(uri).map_err(|_|failure())?;
        self.handle.output.begin_epoch(generation).map_err(|_|failure())?;
        model.track=uri.into();model.native_id=None;model.seek_pending=None;model.seek_completed=false;model.position_base=0;model.position_samples=0;
        model.file=Some(file);model.duration_ms=None;model.baseline_samples=0;model.baseline_starts=output.4;model.baseline_stops=output.5;
        model.baseline_helper_stops=self.handle.output.recovery_status().map_err(|_|failure())?.2;
        model.completion=CompletionView {generation,..CompletionView::default()};
        model.structural_evidence=None;
        model.pause_settled_by_terminal=false;
        let item=AudioItem {track_id:track,uri:uri.into(),files:AudioFiles([(AudioFileFormat::OGG_VORBIS_160,file)].into_iter().collect()),
            name:"synthetic".into(),covers:vec![],language:vec![],duration_ms:1000,is_explicit:false,availability:Ok(()),alternatives:None,
            unique_fields:UniqueFields::Track {artists:ArtistsWithRole(vec![]),album:"synthetic".into(),album_artists:vec![],popularity:0,number:1,disc_number:1}};
        Ok(if reuse {player.fixture_reuse_decoder(steps)} else {player.fixture_decoder(item,steps)})
    }

    pub fn enqueue_strict_ogg_fixture(&self,bytes:Vec<u8>,declared_len:Option<u64>)->Result<tokio::sync::oneshot::Receiver<std::result::Result<(),()>>> {
        self.enqueue_strict_ogg_fixture_inner(bytes,declared_len,false,0,false)
    }
    pub fn enqueue_strict_ogg_position_fixture(&self,bytes:Vec<u8>,declared_len:Option<u64>,position_ms:u32)->Result<tokio::sync::oneshot::Receiver<std::result::Result<(),()>>> {
        self.enqueue_strict_ogg_fixture_inner(bytes,declared_len,false,position_ms,false)
    }
    pub fn enqueue_strict_ogg_reuse_fixture(&self,bytes:Vec<u8>,declared_len:Option<u64>)->Result<tokio::sync::oneshot::Receiver<std::result::Result<(),()>>> {
        self.enqueue_strict_ogg_fixture_inner(bytes,declared_len,true,0,false)
    }
    pub(crate) fn enqueue_strict_ogg_fixture_inner(&self,bytes:Vec<u8>,declared_len:Option<u64>,reuse:bool,position_ms:u32,paused:bool)->Result<tokio::sync::oneshot::Receiver<std::result::Result<(),()>>> {
        self.enqueue_strict_ogg_source_fixture(bytes,declared_len,reuse,position_ms,paused,None)
    }
    pub(crate) fn enqueue_strict_ogg_source_fixture(&self,bytes:Vec<u8>,declared_len:Option<u64>,reuse:bool,position_ms:u32,paused:bool,
        source:Option<librespot_playback::player::FixtureSeekSource>)->Result<tokio::sync::oneshot::Receiver<std::result::Result<(),()>>> {
        use librespot_metadata::{audio::{AudioFileFormat,AudioFiles,AudioItem,UniqueFields},artist::ArtistsWithRole};
        crate::host_only(true)?;
        let declared_len=declared_len.unwrap_or(bytes.len() as u64);
        if bytes.is_empty() || bytes.len()>4*1024*1024 || declared_len==0 || declared_len>4*1024*1024 {return Err(failure());}
        let uri=playback::TRACK;
        let track=SpotifyUri::from_uri(uri).map_err(|_|failure())?;
        let file=FileId([7;20]);
        let player=self.owner.as_ref().ok_or_else(failure)?.player().map_err(|_|failure())?;
        let mut model=self.handle.model.lock().map_err(|_|failure())?;
        if model.failed {return Err(failure());}
        let output=self.handle.output.snapshot().map_err(|_|failure())?;
        let generation=model.controller.request_restore(uri,paused).map_err(|_|failure())?;
        if self.handle.output.begin_epoch(generation).is_err() {model.failed=true;return Err(failure());}
        model.track=uri.into();model.native_id=None;model.seek_pending=None;model.seek_completed=false;model.position_base=position_ms as u64;model.restore_paused=paused;model.position_samples=0;
        model.file=Some(file);model.duration_ms=None;model.baseline_samples=0;model.baseline_starts=output.4;model.baseline_stops=output.5;
        model.baseline_helper_stops=self.handle.output.recovery_status().map_err(|_|failure())?.2;
        model.completion=CompletionView {generation,..CompletionView::default()};
        model.structural_evidence=None;model.pause_settled_by_terminal=false;
        let item=AudioItem {track_id:track,uri:uri.into(),files:AudioFiles([(AudioFileFormat::OGG_VORBIS_160,file)].into_iter().collect()),
            name:"synthetic".into(),covers:vec![],language:vec![],duration_ms:30000,is_explicit:false,availability:Ok(()),alternatives:None,
            unique_fields:UniqueFields::Track {artists:ArtistsWithRole(vec![]),album:"synthetic".into(),album_artists:vec![],popularity:0,number:1,disc_number:1}};
        Ok(if let Some(source)=source {player.fixture_strict_ogg_controlled(item,bytes,declared_len,position_ms,paused,source)}
            else if reuse {player.fixture_reuse_strict_ogg(bytes,declared_len)}else{player.fixture_strict_ogg_restore(item,bytes,declared_len,position_ms,paused)})
    }
    /// Host-only access to the actual production seek command, with no public IPC route.
    pub fn fixture_seek(&self,position_ms:u32)->Result<()> {
        crate::host_only(true)?;
        let mut model=self.handle.model.lock().map_err(|_|failure())?;
        if model.failed || !matches!(model.controller.snapshot().phase,Phase::Playing|Phase::Paused) {return Err(failure());}
        model.structural_evidence=None;
        self.owner.as_ref().ok_or_else(failure)?.player().map_err(|_|failure())?.seek(position_ms);
        Ok(())
    }

    pub fn fixture_latch_invalid_failure(&self) -> Result<()> {
        crate::host_only(true)?;
        if !self.session.is_invalid(){return Err(failure());}
        self.handle.latch_failure();Ok(())
    }
}

impl ResidentPlayer {
    async fn ready_for_output(&self, cancellation: &mut Cancellation) -> Result<()> {
        let result = tokio::select! { biased;
            _ = self.session.invalidated() => return Err(Failure::new("session_invalidated", 1)),
            _ = cancellation.as_mut() => return Err(Failure::new("audio_retry", 1)),
            ready = crate::managed_audio::ensure_available() => ready,
        };
        // A helper reply may coincide with session loss before the periodic
        // recovery monitor cancels this worker. Preserve its clean handoff.
        if self.session.is_invalid() {
            return Err(Failure::new("session_invalidated", 1));
        }
        result
    }
    #[cfg(any(test, feature = "qualification"))]
    pub async fn select(&self, uri: &str, cancellation: &mut Cancellation) -> Result<()> {
        self.select_at(uri,cancellation,Instant::now(),0).await
    }
    pub async fn select_at(&self, uri:&str, cancellation:&mut Cancellation, started:Instant, stop_ms:u64)->Result<()> {
        let state = self.handle.snapshot()?;
        if state.failed
            || state.control_pending
            || state.load_pending
            || !matches!(state.phase, "idle" | "stopped")
        {
            return Err(failure());
        }
        let before_prepare_ms=started.elapsed().as_millis()as u64;
        let mut timing=playback::PrepareTiming{stop_ms,..Default::default()};
        let prepared=playback::preflight_timed(&self.session,uri,true,cancellation,&mut timing).await?;
        if prepared.requested.to_uri().ok().as_deref()!=Some(uri) { return Err(failure()); }
        // Queue steps can start with no helper. A direct selection can also
        // lose the previously checked helper while resolving the track.
        self.ready_for_output(cancellation).await?;
        self.handle.output.arm_timing(started,before_prepare_ms,timing);
        self.enqueue_prepared(prepared)?;
        self.handle.wait_for("playing", 45, cancellation).await
    }

    // Caller holds the enrollment admission mutex through this enqueue. Preflight
    // may await network work, but a Stop/Logout cannot cross this final fence.
    pub fn load_restore(&self,uri:&str,prepared:librespot_playback::player::PreparedAudio,position_ms:u32,paused:bool)->Result<()> {
        let view=self.handle.snapshot()?;
        if view.failed||view.control_pending||view.load_pending||view.phase!="idle" {return Err(failure());}
        if prepared.requested.to_uri().ok().as_deref()!=Some(uri){return Err(failure());}
        let source=prepared.item.uri.clone();
        self.enqueue_restore(&source,Some(prepared.file),Some(prepared),position_ms,paused)
    }
    pub fn restore_control(&self,paused:bool)->Result<()> {
        self.enqueue_control(if paused {"pause"}else{"resume"})
    }
    // Terminal cancellation may cross an admitted Resume. Close output admission and
    // send Stop directly; the enrollment owner immediately closes/joins us.
    pub fn cancel_restore(&self)->Result<()> {
        self.handle.output.closing().map_err(|_|failure())?;
        self.owner.as_ref().ok_or_else(failure)?.player().map_err(|_|failure())?.stop();
        Ok(())
    }
    pub async fn wait_restore(&self,paused:bool,cancel:&mut Cancellation)->Result<()> {
        self.handle.wait_for(if paused {"paused"}else{"playing"},45,cancel).await
    }
    #[cfg(any(test, feature = "qualification"))]
    pub async fn select_fixture_no_preflight(
        &self,
        uri: &str,
        cancellation: &mut Cancellation,
    ) -> Result<()> {
        crate::host_only(true)?;
        self.enqueue_load(uri, None)?;
        self.handle.wait_for("playing", 45, cancellation).await
    }
    fn enqueue_prepared(&self, prepared: librespot_playback::player::PreparedAudio) -> Result<()> {
        let source_uri=prepared.item.uri.clone();
        self.enqueue_load_inner(&source_uri, Some(prepared.file), Some(prepared))
    }
    #[cfg(any(test, feature = "qualification"))]
    fn enqueue_load(&self, uri: &str, file: Option<FileId>) -> Result<()> {
        self.enqueue_load_inner(uri, file, None)
    }
    fn enqueue_load_inner(&self, uri: &str, file: Option<FileId>, prepared: Option<librespot_playback::player::PreparedAudio>) -> Result<()> {
        self.enqueue_restore(uri,file,prepared,0,false)
    }
    fn enqueue_restore(&self,uri:&str,file:Option<FileId>,prepared:Option<librespot_playback::player::PreparedAudio>,position_ms:u32,paused:bool)->Result<()> {
        let track = SpotifyUri::from_uri(uri).map_err(|_| failure())?;
        let owner = self.owner.as_ref().ok_or_else(failure)?;
        let player = owner.player().map_err(|_| failure())?;
        let mut model = self.handle.model.lock().map_err(|_| failure())?;
        if model.failed {
            return Err(failure());
        }
        let output = self.handle.output.snapshot().map_err(|_| failure())?;
        let generation = model.controller.request_restore(uri,paused).map_err(|_| failure())?;
        model.restore_paused=paused;
        if self.handle.output.begin_epoch(generation).is_err() {
            model.failed = true;
            return Err(failure());
        }
        model.file = file;
        model.duration_ms=None;
        model.track=uri.into();model.native_id=None;model.seek_pending=None;model.seek_completed=false;
        model.position_base=position_ms as u64;model.position_samples=0;
        model.baseline_samples = 0;
        model.baseline_starts = output.4;
        model.baseline_stops = output.5;
        model.baseline_helper_stops=self.handle.output.recovery_status().map_err(|_|failure())?.2;
        model.completion=CompletionView {generation,..CompletionView::default()};
        model.structural_evidence=None;
        model.pause_settled_by_terminal=false;
        if let Some(prepared) = prepared { player.load_prepared_at(prepared,!paused,position_ms); }
        else { player.load(track, !paused, position_ms); }
        Ok(())
    }
    fn enqueue_control(&self, command: &str) -> Result<()> {
        // snapshot incorporates accepted PCM before a caller requests pause.
        self.handle.snapshot()?;
        let player = self
            .owner
            .as_ref()
            .ok_or_else(failure)?
            .player()
            .map_err(|_| failure())?;
        let mut model = self.handle.model.lock().map_err(|_| failure())?;
        if model.failed {
            return Err(failure());
        }
        let output = self.handle.output.snapshot().map_err(|_| failure())?;
        let fence = u64::from(self.handle.ingress.load(Ordering::SeqCst));
        match command {
            "pause" => model.controller.request_pause(fence),
            "resume" => model.controller.request_resume(fence),
            "stop" => model.controller.request_stop(fence),
            _ => return Err(failure()),
        }
        .map_err(|_| failure())?;
        model.pause_settled_by_terminal=false;
        model.baseline_samples = output.0;
        model.baseline_starts = output.4;
        model.baseline_stops = output.5;
        if command == "pause" {
            self.handle.output.interrupt_for_pause().map_err(|_| failure())?;
        } else if command == "stop" {
            self.handle.output.interrupt().map_err(|_| failure())?;
        }
        match command {
            "pause" => player.pause(),
            "resume" => player.play(),
            "stop" => player.stop(),
            _ => unreachable!(),
        }
        Ok(())
    }
    pub async fn seek(&self,generation:u64,position_ms:u32,cancellation:&mut Cancellation)->Result<()> {
        let mut changed=self.handle.subscribe();
        let view=self.handle.snapshot()?;
        if view.generation!=generation||view.failed||view.load_pending||view.control_pending
            ||!matches!(view.phase,"playing"|"paused")||!view.duration_ms.is_some_and(|d|position_ms<d) {
            return Err(failure());
        }
        {
            let mut model=self.handle.model.lock().map_err(|_|failure())?;
            let current=model.controller.snapshot();
            if model.failed || current.generation!=generation || current.load_pending || current.control_pending
                || !matches!(current.phase,Phase::Playing|Phase::Paused) {return Err(failure());}
            model.seek_pending=Some(u64::from(self.handle.ingress.load(Ordering::SeqCst)));
            model.structural_evidence=None;model.seek_completed=false;
            model.completion=CompletionView {generation,..CompletionView::default()};
            if view.sink_running {self.handle.output.interrupt_for_seek().map_err(|_|failure())?;}
            self.owner.as_ref().ok_or_else(failure)?.player().map_err(|_|failure())?.seek(position_ms);
        }
        let player=self.owner.as_ref().ok_or_else(failure)?.player().map_err(|_|failure())?;
        let mut watchdog=SeekWatchdog::new(player.seek_read_progress());
        let result=async {
            loop {
                let view=self.handle.snapshot()?;
                if view.failed||!matches!(view.phase,"playing"|"paused"|"stopped") {return Err(failure());}
                if self.handle.model.lock().map_err(|_|failure())?.seek_pending.is_none(){return Ok(());}
                let cancelled=tokio::select! {
                    biased;
                    _=&mut *cancellation=>true,
                    change=changed.changed()=>{change.map_err(|_|failure())?;false},
                    _=tokio::time::sleep(Duration::from_millis(100))=>false,
                };
                // A Seeked/Stopped callback owns completion even at a deadline.
                if self.handle.model.lock().map_err(|_|failure())?.seek_pending.is_none(){continue;}
                if cancelled || watchdog.expired(player.seek_read_progress()) {
                    // Cancellation wakes the actual source reader before Stop is
                    // queued. Drain using an independent bound even if the caller
                    // cancellation has fired; only a confirmed Stop is recoverable.
                    let mut drain:Cancellation=Box::pin(std::future::pending());
                    return self.stop(&mut drain).await;
                }
            }
        }.await;
        if result.is_err(){self.handle.latch_failure();}
        result
    }
    pub async fn pause(&self, cancellation: &mut Cancellation) -> Result<()> {
        self.enqueue_control("pause")?;
        self.handle.wait_for("paused", 5, cancellation).await
    }
    pub async fn resume(&self, cancellation: &mut Cancellation) -> Result<()> {
        // Pause has already closed the output stream. The helper can retire
        // while the decoder and its position remain valid. Reacquire it
        // before queuing Play, never replay an unacknowledged audio block.
        let view = self.handle.snapshot()?;
        if view.phase != "paused" || view.failed || view.control_pending || view.load_pending {
            return Err(failure());
        }
        self.ready_for_output(cancellation).await?;
        self.enqueue_control("resume")?;
        self.handle.wait_for("playing", 5, cancellation).await
    }
    pub async fn stop(&self, cancellation: &mut Cancellation) -> Result<()> {
        let (state,stop_pending,_) = self.handle.observation()?;
        // A user Stop may take over the seek watchdog's drain after during()
        // drops that future. Join its existing fenced callback, never enqueue
        // another control against the controller's Pending::Stop.
        if stop_pending {
            return self.handle.wait_for("stopped",5,cancellation).await;
        }
        if matches!(state.phase, "idle" | "stopped")
            && !state.failed
            && !state.control_pending
            && !state.load_pending
        {
            return Ok(());
        }
        self.enqueue_control("stop")?;
        self.handle.wait_for("stopped", 5, cancellation).await
    }
    pub fn output_failed(&self) -> Result<bool> {
        self.handle.output.snapshot().map(|v|v.3).map_err(|_|failure())
    }
    pub async fn close_invalidated(&mut self) -> Result<()> {
        if !self.session.is_invalid() { return Err(failure()); }
        if self.closing.is_none() {
            let before=self.handle.output.snapshot().map_err(|_|failure())?;
            let helper_before=self.handle.output.recovery_status().map_err(|_|failure())?;
            let completed=self.owner.as_mut().ok_or_else(failure)?.recovery_stop().map_err(|_|failure())?;
            tokio::time::timeout(Duration::from_secs(5),completed).await
                .map_err(|_|Failure::new("session_recovery_stop",4))?
                .map_err(|_|Failure::new("session_recovery_stop",13))?
                .map_err(|_|Failure::new("session_recovery_helper",13))?;
            let after=self.handle.output.snapshot().map_err(|_|failure())?;
            if after.2 || after.3 || (before.2 && after.5<=before.5) {return Err(failure());}
            let helper_after=self.handle.output.recovery_status().map_err(|_|failure())?;
            if helper_after.0 || helper_after.1 || (helper_before.1 && helper_after.2<=helper_before.2) {return Err(failure());}
            self.owner.as_mut().ok_or_else(failure)?.confirm_recovery_stop().map_err(|_|failure())?;
        }
        self.close_with_invalid(true).await
    }
    pub(crate) fn poll_failed_stop(&mut self) -> Result<bool> {
        {
            let model = self.handle.model.lock().map_err(|_| failure())?;
            let active = model.controller.snapshot();
            let end = model.completion;
            if !active.stop_pending || !end.terminal_observed || !end.failed
                || end.generation != active.generation || self.session.is_invalid()
            {
                return Ok(false);
            }
        }
        self.begin_retire_playback()?;
        self.poll_join()
    }
    fn begin_retire_playback(&mut self) -> Result<()> {
        self.handle.latch_failure();
        if self.closing.is_none() {
            self.handle.model.lock().map_err(|_|failure())?.controller.request_close().map_err(|_|failure())?;
            self.closing=Some(self.owner.as_mut().ok_or_else(failure)?.begin_close_playback().map_err(|_|failure())?);
            self.owner.take(); // Empty native owner; no Session shutdown.
        }
        Ok(())
    }
    pub async fn retire_playback(&mut self)->Result<()> {
        if self.handle.snapshot()?.join_complete {return Ok(());}
        self.begin_retire_playback()?;
        self.finish_close().await
    }
    pub async fn close(&mut self) -> Result<()> { self.close_with_invalid(false).await }
    async fn close_with_invalid(&mut self, invalidated: bool) -> Result<()> {
        if self.handle.snapshot()?.join_complete {
            return Ok(());
        }
        if self.closing.is_none() {
            self.handle
                .model
                .lock()
                .map_err(|_| failure())?
                .controller
                .request_close()
                .map_err(|_| failure())?;
            let owner = self.owner.take().ok_or_else(failure)?;
            self.closing = Some(if invalidated { owner.begin_close_invalidated() } else { owner.begin_close() }.map_err(|_| failure())?);
        }
        self.finish_close().await
    }
    fn poll_join(&mut self) -> Result<bool> {
        if !self.closing.as_mut().ok_or_else(failure)?.poll().map_err(|_| failure())? {
            return Ok(false);
        }
        let mut model = self.handle.model.lock().map_err(|_| failure())?;
        model.controller.confirm_player_join().map_err(|_| failure())?;
        // A Stop can preempt a seek before its callback. Only a definitive
        // join proves that no callback from that owner can still arrive.
        model.seek_pending = None;
        self.closing.take();
        Ok(true)
    }
    async fn finish_close(&mut self)->Result<()> {
        // Cancellation wakes cooperative network/read waits; arbitrary filesystem syscalls remain unbounded.
        // This observes cleanup for 15 seconds; expiry fails and Drop transfers ownership to a reaper.
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if self.poll_join()? {
                return Ok(());
            }
            // Expiry retains the handle until Drop transfers it to a reaper.
            if Instant::now() > deadline {
                return Err(Failure::new("playback_cleanup", 4));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}
impl Drop for ResidentPlayer {
    fn drop(&mut self) {
        let _ = self.handle.output.closing();
        // Fallback destruction transfers unfinished joins and Session ownership to a reaper.
        drop(self.owner.take());
        drop(self.closing.take());
    }
}

#[cfg(any(test, feature = "qualification"))]
pub async fn fixture_checks() -> Result<(u32, u64)> {
    use librespot_core::config::SessionConfig;
    let mut checks = 0;
    let mut check = |value: bool| {
        checks += 1;
        if value { Ok(()) } else { Err(failure()) }
    };
    let config = SessionConfig {
        client_id: crate::protocol::CLIENT_ID.into(),
        proxy: None,
        autoplay: Some(false),
        ..Default::default()
    };
    let session = Session::new(config, None);
    let mut resident = ResidentPlayer::new(session);
    check(
        resident
            .owner
            .as_ref()
            .is_some_and(NativeOwner::alive_and_sole_owner),
    )?;
    let mut cancel: Cancellation = Box::pin(std::future::pending());
    resident.stop(&mut cancel).await?;
    check(resident.handle.snapshot()?.phase == "idle")?;
    // This bypasses only the metadata/key preflight, not Player::load or callbacks.
    // No Session connection, grant, token or real audio is supplied.
    resident.enqueue_load(playback::TRACK, None)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = resident.handle.snapshot()?;
        if state.phase == "loading" {
            break;
        }
        if state.failed || Instant::now() > deadline {
            return Err(failure());
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    check(
        resident
            .handle
            .model
            .lock()
            .map_err(|_| failure())?
            .controller
            .snapshot()
            .native_id_bound,
    )?;
    check(resident.handle.snapshot()?.pcm_samples == 0)?;
    // Stop while Loading exercises genuine serial command/callback behavior without PCM.
    resident.stop(&mut cancel).await?;
    check(resident.handle.snapshot()?.phase == "stopped")?;
    check(resident.handle.snapshot()?.pcm_samples == 0)?;
    check(
        resident
            .handle
            .model
            .lock()
            .map_err(|_| failure())?
            .controller
            .snapshot()
            .counters
            .stops_confirmed
            == 1,
    )?;
    check(resident.pause(&mut cancel).await.is_err())?;
    check(resident.resume(&mut cancel).await.is_err())?;
    // Exercise the public Load -> immediate Stop race repeatedly without waiting
    // for native Loading. It is distinct from the first observed Loading case.
    for _ in 0..8 {
        resident.enqueue_load(playback::TRACK, None)?;
        resident.stop(&mut cancel).await?;
        let state = resident.handle.snapshot()?;
        check(state.phase == "stopped" && !state.load_pending && state.pcm_samples == 0)?;
    }
    // Final Arc drop must also join the canceled loader, not just receive Stopped.
    resident.close().await?;
    let view = resident.handle.snapshot()?;
    check(
        view.join_complete && view.phase == "closed" && view.pcm_samples == 0 && !view.sink_running,
    )?;
    resident.close().await?;
    check(resident.handle.snapshot()?.join_complete)?;
    check(resident.enqueue_load(playback::TRACK, None).is_err())?;
    let callbacks = resident
        .handle
        .model
        .lock()
        .map_err(|_| failure())?
        .callbacks;
    check(callbacks >= 3)?;
    Ok((checks, callbacks))
}

/// Real enum-to-controller mapping, with explicitly fabricated events and PCM.
#[cfg(any(test, feature = "qualification"))]
pub fn synthetic_callback_checks() -> Result<u32> {
    use crate::native_player::PacedSink;
    use librespot_metadata::artist::ArtistsWithRole;
    use librespot_metadata::audio::{AudioFileFormat, AudioFiles, AudioItem, UniqueFields};
    use librespot_playback::{audio_backend::Sink, convert::Converter, decoder::AudioPacket};
    let mut checks = 0;
    let mut check = |value: bool| {
        checks += 1;
        if value { Ok(()) } else { Err(failure()) }
    };
    let handle = PlaybackHandle::new();
    let track = SpotifyUri::from_uri(playback::TRACK).map_err(|_| failure())?;
    let file = FileId([7; 20]);
    {
        let mut model = handle.model.lock().map_err(|_| failure())?;
        let generation = model
            .controller
            .request_load(playback::TRACK)
            .map_err(|_| failure())?;
        model.file = Some(file);
        handle
            .output
            .begin_epoch(generation)
            .map_err(|_| failure())?;
    }
    handle.on_event(&PlayerEvent::PlayRequestIdChanged { play_request_id: 0 });
    handle.on_event(&PlayerEvent::Loading {
        play_request_id: 0,
        track_id: track.clone(),
        position_ms: 0,
    });
    let item = AudioItem {
        track_id: track.clone(),
        uri: playback::TRACK.into(),
        files: AudioFiles(
            [(AudioFileFormat::OGG_VORBIS_160, file)]
                .into_iter()
                .collect(),
        ),
        name: "synthetic".into(),
        covers: vec![],
        language: vec![],
        duration_ms: 60000,
        is_explicit: false,
        availability: Ok(()),
        alternatives: None,
        unique_fields: UniqueFields::Track {
            artists: ArtistsWithRole(vec![]),
            album: "synthetic".into(),
            album_artists: vec![],
            popularity: 0,
            number: 1,
            disc_number: 1,
        },
    };
    handle.on_event(&PlayerEvent::TrackChanged {
        audio_item: Box::new(item.clone()),
    });
    handle.on_event(&PlayerEvent::Playing {
        play_request_id: 0,
        track_id: track.clone(),
        position_ms: 0,
    });
    check(handle.snapshot()?.phase == "loading")?;
    let mut sink = PacedSink::new(handle.output.clone());
    let mut converter = Converter::new(None);
    sink.start().map_err(|_| failure())?;
    check(handle.snapshot()?.phase == "loading")?;
    sink.write(AudioPacket::Samples(vec![0.25; 882]), &mut converter)
        .map_err(|_| failure())?;
    check(handle.snapshot()?.phase == "playing")?;
    check(handle.snapshot()?.pcm_samples == 882)?;
    {
        let mut model = handle.model.lock().map_err(|_| failure())?;
        let fence = u64::from(handle.ingress.load(Ordering::SeqCst));
        model
            .controller
            .request_pause(fence)
            .map_err(|_| failure())?;
        model.baseline_stops = handle.output.snapshot().map_err(|_| failure())?.5;
    }
    check(handle.snapshot()?.phase == "playing" && handle.snapshot()?.control_pending)?;
    sink.stop().map_err(|_| failure())?;
    handle.on_event(&PlayerEvent::Paused {
        play_request_id: 0,
        track_id: track.clone(),
        position_ms: 10,
    });
    check(handle.snapshot()?.phase == "paused" && !handle.snapshot()?.control_pending)?;
    let paused = handle.snapshot()?.pcm_samples;
    std::thread::sleep(Duration::from_millis(10));
    check(handle.snapshot()?.pcm_samples == paused)?;
    {
        let mut model = handle.model.lock().map_err(|_| failure())?;
        let fence = u64::from(handle.ingress.load(Ordering::SeqCst));
        model
            .controller
            .request_resume(fence)
            .map_err(|_| failure())?;
        let output = handle.output.snapshot().map_err(|_| failure())?;
        model.baseline_samples = output.0;
        model.baseline_starts = output.4;
    }
    handle.on_event(&PlayerEvent::Playing {
        play_request_id: 0,
        track_id: track.clone(),
        position_ms: 10,
    });
    check(handle.snapshot()?.phase == "paused")?;
    sink.start().map_err(|_| failure())?;
    check(handle.snapshot()?.phase == "paused")?;
    sink.write(AudioPacket::Samples(vec![0.25; 882]), &mut converter)
        .map_err(|_| failure())?;
    check(handle.snapshot()?.phase == "playing" && handle.snapshot()?.pcm_samples > paused)?;
    {
        let mut model = handle.model.lock().map_err(|_| failure())?;
        model
            .controller
            .request_stop(u64::from(handle.ingress.load(Ordering::SeqCst)))
            .map_err(|_| failure())?;
    }
    sink.stop().map_err(|_| failure())?;
    handle.on_event(&PlayerEvent::Stopped {
        play_request_id: 0,
        track_id: track.clone(),
    });
    check(handle.snapshot()?.phase == "stopped" && !handle.snapshot()?.sink_running)?;
    let frozen = handle.snapshot()?.pcm_samples;
    std::thread::sleep(Duration::from_millis(10));
    check(handle.snapshot()?.pcm_samples == frozen)?;
    // Position notifications cannot fabricate new playback or a new load acknowledgement.
    handle.on_event(&PlayerEvent::PositionChanged {
        play_request_id: 0,
        track_id: track,
        position_ms: 20,
    });
    check(handle.snapshot()?.phase == "stopped")?;
    // A duplicate/mismatched metadata event fails closed and permanently cancels output.
    handle.on_event(&PlayerEvent::TrackChanged {
        audio_item: Box::new(item),
    });
    check(handle.snapshot()?.failed)?;
    check(sink.start().is_err())?;
    Ok(checks)
}

#[cfg(any(test, feature = "qualification"))]
#[path = "ended_stop_fixtures.rs"]
mod ended_stop_fixtures;

#[cfg(any(test, feature = "qualification"))]
pub async fn ended_stop_fixture_checks() -> Result<(u32, u32)> {
    ended_stop_fixtures::checks().await
}

#[cfg(test)]
#[path="audio_player_containment_tests.rs"]
mod audio_containment;

#[cfg(test)]
mod v8_position_tests {
    use super::*;
    #[test]
    fn v8_position_compensates_downstream_and_clamps_to_duration() {
        assert_eq!(audible_position(0,None),0);
        assert_eq!(audible_position(DOWNSTREAM_FRAMES*2,None),0);
        assert_eq!(audible_position((DOWNSTREAM_FRAMES+44100)*2,None),1000);
        assert_eq!(audible_position((DOWNSTREAM_FRAMES+44100)*2,Some(500)),500);
    }
    #[test]
    fn v8_position_freezes_without_pcm_and_resets_with_generation() {
        use librespot_playback::{audio_backend::Sink,convert::Converter,decoder::AudioPacket};
        let state=PcmState::new();state.begin_epoch(1).unwrap();
        let mut sink=crate::native_player::PacedSink::new(state.clone());sink.start().unwrap();
        for _ in 0..5 {sink.write(AudioPacket::Samples(vec![0.25;8192]),&mut Converter::new(None)).unwrap();}
        let before=audible_position(state.snapshot().unwrap().0,None);assert!(before>0);
        state.interrupt().unwrap();sink.stop().unwrap();
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(audible_position(state.snapshot().unwrap().0,None),before);
        state.begin_epoch(2).unwrap();assert_eq!(audible_position(state.snapshot().unwrap().0,None),0);
    }
}

#[cfg(test)]
#[path="seek_tests.rs"]
mod seek_tests;

#[cfg(test)]
mod wifi_resume_decoder_tests {
    use super::*;
    #[tokio::test(flavor="current_thread")]
    async fn canceled_restore_resume_closes_admission_before_join() {
        let session=Session::new(librespot_core::config::SessionConfig::default(),None);
        let mut p=ResidentPlayer::new_after(session,9).ok().unwrap();
        let loaded=p.enqueue_strict_ogg_fixture_inner(crate::strict_ogg_fixtures::raw_encoded(),None,false,1200,true).ok().unwrap();
        loaded.await.unwrap().unwrap();
        let mut cancel:Cancellation=Box::pin(std::future::pending());
        p.wait_restore(true,&mut cancel).await.ok().unwrap();
        p.restore_control(false).ok().unwrap();
        p.cancel_restore().ok().unwrap();
        assert!(p.handle.output.recovery_status().unwrap().0);
        p.close().await.ok().unwrap();
        let view=p.handle.snapshot().ok().unwrap();assert!(view.join_complete&&!view.sink_running);
    }
    #[tokio::test(flavor="current_thread")]
    async fn restored_decoder_position_and_paused_silence() {
        for paused in [false,true] {
            let session=Session::new(librespot_core::config::SessionConfig::default(),None);
            let mut p=ResidentPlayer::new_after(session,9).ok().unwrap();
            let loaded=p.enqueue_strict_ogg_fixture_inner(crate::strict_ogg_fixtures::raw_encoded(),None,false,1200,paused).ok().unwrap();
            loaded.await.unwrap().unwrap();
            let mut cancel:Cancellation=Box::pin(std::future::pending());
            p.handle.wait_for(if paused {"paused"}else{"playing"},3,&mut cancel).await.ok().unwrap();
            let v=p.handle.snapshot().ok().unwrap();
            assert_eq!(v.generation,11);assert!(v.position_ms>=1200);assert!(!v.load_pending&&!v.failed);
            if paused {assert!(!v.sink_running);assert_eq!(v.pcm_samples,0);}
            if paused {
                p.restore_control(false).ok().unwrap();
                assert!(p.handle.model.lock().unwrap().controller.snapshot().resume_pending);
                p.wait_restore(false,&mut cancel).await.ok().unwrap();
                assert_eq!(p.handle.snapshot().ok().unwrap().phase,"playing");
            }
            p.close().await.ok().unwrap();
        }
    }
}

#[cfg(test)]
mod resilience_tests {
    use super::*;
    #[tokio::test(flavor="current_thread")]
    async fn real_decoder_failures_project_decoder_reason() {
        for terminal in [FixtureDecoderStep::DecodeFailure,FixtureDecoderStep::ReadFailure] {
            let session=Session::new(librespot_core::config::SessionConfig::default(),None);
            let mut player=ResidentPlayer::new(session.clone());
            player.enqueue_completion_fixture(vec![FixtureDecoderStep::Samples(vec![0.25;882]),terminal]).ok().unwrap().await.unwrap().unwrap();
            let handle=player.handle();let end=Instant::now()+Duration::from_secs(2);
            while !handle.completion_snapshot().ok().unwrap().terminal_observed {
                assert!(Instant::now()<end);tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let view=handle.snapshot().ok().unwrap();assert!(view.failed);assert_eq!(view.failure,Some("decoder"));
            assert!(player.retire_playback().await.is_ok());session.shutdown();
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn model_failure_fences_decoder_and_late_seek_without_self_waking() {
        let session=Session::new(librespot_core::config::SessionConfig::default(),None);
        let mut player=ResidentPlayer::new(session.clone());
        let mut steps=(0..4).map(|_|FixtureDecoderStep::Samples(vec![0.25;8192])).collect::<Vec<_>>();
        steps.push(FixtureDecoderStep::Exhausted);
        assert!(player.enqueue_completion_fixture(steps).ok().unwrap().await.unwrap().is_ok());
        let handle=player.handle();
        let end=Instant::now()+Duration::from_secs(2);
        while !handle.output.waiting_fixture().unwrap(){assert!(Instant::now()<end);tokio::time::sleep(Duration::from_millis(1)).await;}
        handle.latch_failure();assert!(handle.output.snapshot().unwrap().3);
        assert!(handle.output.seek_flushed().is_err());
        while !handle.completion_snapshot().ok().unwrap().terminal_observed {
            assert!(Instant::now()<end);tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // Latching again publishes nothing. Checked once the player has settled: until then the sink's own stop after
        // the failed write legitimately publishes, and racing it made this assertion depend on thread timing.
        let changes=handle.subscribe();
        handle.latch_failure();assert!(!changes.has_changed().unwrap());
        let completion=handle.completion_snapshot().ok().unwrap();
        assert_eq!(completion.reason,"sink_failure");assert!(completion.pcm_samples<32768);
        assert!(handle.snapshot().ok().unwrap().failed);
        // Failure needs the playback retirement path; ordinary close refuses a
        // failed/invalid controller rather than claiming a qualified join.
        assert!(player.retire_playback().await.is_ok());session.shutdown();
    }
}
