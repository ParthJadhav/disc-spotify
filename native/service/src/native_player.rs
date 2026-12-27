//! A paced discard sink and final-Arc Player ownership. No device/audio-file output.
use crate::audio_transport::{self, IoCancellation, Transport};
use crate::pacing::{self, Pacer};
use librespot_core::Session;
use librespot_playback::{
    audio_backend::{Sink, SinkError, SinkResult},
    config::PlayerConfig,
    convert::Converter,
    decoder::AudioPacket,
    mixer::NoOpVolume,
    player::Player,
};
use std::{
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

// Bound live Players plus unfinished joins on the 128 MiB target. A permit
// follows sole ownership through cleanup and is released only after the join.
const MAX_PLAYER_OWNERS:usize=3;
static PLAYER_OWNERS:Mutex<usize>=Mutex::new(0);
struct PlayerPermit;
impl PlayerPermit {
    fn acquire()->Option<Self> {
        let mut count=PLAYER_OWNERS.lock().unwrap_or_else(|e|e.into_inner());
        if *count>=MAX_PLAYER_OWNERS {return None;}
        *count+=1;Some(Self)
    }
}
impl Drop for PlayerPermit {
    fn drop(&mut self) {*PLAYER_OWNERS.lock().unwrap_or_else(|e|e.into_inner())-=1;}
}

// Separate synthetic output accounting; never included in admitted media samples.
#[cfg(any(test, feature = "qualification"))]
static EOS_SYNTHETIC_FRAMES: Mutex<u64> = Mutex::new(0);
const EOS_PACKETS:u64=50;
const EOS_PACKET_FRAMES:u64=352;
const EOS_PLAYOUT:Duration=Duration::from_millis(160); // One configured 7056-frame PCM period.
const EOS_FINISH_CAP:Duration=Duration::from_secs(2);
const EOS_EXCHANGE_RESERVE:Duration=Duration::from_millis(750);

#[cfg(any(test, feature = "qualification"))]
pub fn eos_synthetic_frames_fixture()->crate::Result<u64> {
    crate::host_only(true)?;
    Ok(*EOS_SYNTHETIC_FRAMES.lock().map_err(|_|crate::Failure::new("completion_fixture",9))?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Interruption { Quiesce, Seek, Pause }

#[derive(Default, PartialEq, Eq)]
enum Replacement {
    #[default]
    Unused,
    Starting,
    Spent,
}

#[derive(Default)]
struct Output {
    pacer: Pacer,
    epoch: u64,
    replacement: Replacement,
    running: bool,
    closing: bool,
    failed: bool,
    failure: Option<&'static str>,
    samples: u64,
    nonzero: u64,
    starts: u64,
    stops: u64,
    waiting: bool,
    notify_pcm: bool,
    pacer_ms: u64,
    decoded_ms: u64,
    interrupt_epoch: u64,
    interruption: Option<Interruption>,
    helper_started: bool,
    helper_stops: u64,
    seek_baseline: u64,
    timing: Option<(Instant,u64,crate::playback::PrepareTiming,Instant)>,
}
struct Shared {
    output: Mutex<Output>,
    wake: Condvar,
    clock: Instant,
    io: IoCancellation,
    changed: tokio::sync::watch::Sender<()>,
}
#[derive(Clone)]
pub struct PcmState(Arc<Shared>);

// A cancelled or dropped Pause wait must end the grace period too. The
// interrupt epoch prevents a stale guard from cancelling a later exchange.
pub(crate) struct PausedStart<'a> {
    shared: &'a Shared,
    interrupt: u64,
}
impl Drop for PausedStart<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.output.lock() {
            if state.interrupt_epoch == self.interrupt && state.interruption == Some(Interruption::Pause)
                && state.replacement == Replacement::Starting {
                state.interruption = Some(Interruption::Quiesce);
                self.shared.io.cancel();
            }
        }
    }
}

impl PcmState {
    pub fn new() -> Self {
        Self(Arc::new(Shared {
            output: Mutex::new(Output {
                pacer: if crate::service_config::settings().is_some_and(|s| s.persistent) {
                    Pacer::persistent_immediate()
                } else {
                    Pacer::default()
                },
                ..Default::default()
            }),
            wake: Condvar::new(),
            clock: Instant::now(),
            io: IoCancellation::default(),
            changed: tokio::sync::watch::channel(()).0,
        }))
    }
    pub(crate) fn arm_timing(&self,start:Instant,before:u64,timing:crate::playback::PrepareTiming) {
        if std::env::var_os("DISC_PLAYBACK_DIAGNOSTIC").as_deref()==Some(std::ffi::OsStr::new("1")) {
            self.0.output.lock().unwrap_or_else(|e|e.into_inner()).timing=Some((start,before,timing,Instant::now()));
        }
    }
    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<()> { self.0.changed.subscribe() }
    pub(crate) fn notify(&self) { self.0.changed.send_replace(()); }
    pub fn begin_epoch(&self, epoch: u64) -> Result<(), ()> {
        let mut state = self.0.output.lock().map_err(|_| ())?;
        if state.running || state.closing || state.failed || epoch <= state.epoch {
            return Err(());
        }
        state.epoch = epoch;
        state.replacement = Replacement::Unused;
        state.samples = 0;
        state.nonzero = 0;
        Ok(())
    }
    pub fn snapshot(&self) -> Result<(u64, u64, bool, bool, u64, u64), ()> {
        let state = self.0.output.lock().map_err(|_| ())?;
        Ok((
            state.samples,
            state.nonzero,
            state.running,
            state.failed,
            state.starts,
            state.stops,
        ))
    }
    pub fn failure_reason(&self)->Option<&'static str> {self.0.output.lock().ok().and_then(|s|s.failure)}
    pub fn recovery_status(&self) -> Result<(bool, bool, u64), ()> {
        let state=self.0.output.lock().map_err(|_|())?;
        Ok((state.closing,state.helper_started,state.helper_stops))
    }
    pub fn terminal_status(&self) -> Result<(bool,bool,u64,bool),()> {
        let state=self.0.output.lock().map_err(|_|())?;
        Ok((state.closing,state.helper_started,state.helper_stops,state.interruption.is_some()))
    }
    pub fn interrupt(&self) -> Result<(), ()> {
        self.interrupt_for(Interruption::Quiesce)
    }
    pub(crate) fn interrupt_for_seek(&self) -> Result<(), ()> {
        self.interrupt_for(Interruption::Seek)
    }
    pub(crate) fn interrupt_for_pause(&self) -> Result<(), ()> {
        self.interrupt_for(Interruption::Pause)
    }
    pub(crate) fn pausing_start(&self) -> Option<PausedStart<'_>> {
        let state = self.0.output.lock().ok()?;
        if state.interruption != Some(Interruption::Pause) || state.replacement != Replacement::Starting {
            return None;
        }
        Some(PausedStart { shared: &self.0, interrupt: state.interrupt_epoch })
    }
    fn interrupt_for(&self, reason: Interruption) -> Result<(), ()> {
        {
            let mut state = self.0.output.lock().map_err(|_| ())?;
            state.interrupt_epoch = state.interrupt_epoch.checked_add(1).ok_or(())?;
            // Native Pause/Stop has not necessarily reached the Player thread.
            // Cancel packet admission without pretending sink.stop completed.
            state.interruption = Some(reason);
            state.pacer.stop();
            if reason == Interruption::Quiesce && state.replacement == Replacement::Starting {
                // A replacement has no media yet. Close its pending START,
                // without aborting an ordinary DATA or STOP exchange.
                self.0.io.cancel();
            }
            self.0.wake.notify_all();
        }
        Ok(())
    }
    pub fn latch_failure(&self)->Result<(),()> {
        let mut state=self.0.output.lock().map_err(|_|())?;
        state.failed=true;state.interruption=Some(Interruption::Quiesce);state.pacer.stop();
        self.0.wake.notify_all();
        Ok(())
    }
    pub fn closing(&self) -> Result<(), ()> {
        { let mut state = self.0.output.lock().map_err(|_| ())?;
          state.closing = true; state.running = false; state.pacer.close();
          self.0.wake.notify_all(); }
        // Publish closing before shutdown so its expected I/O abort cannot latch failure.
        self.0.io.cancel();
        self.notify();
        Ok(())
    }
    // Called on the decoder thread after the matching helper FLUSH ACK, before new PCM.
    pub fn seek_flushed(&self) -> Result<(), ()> {
        let mut state=self.0.output.lock().map_err(|_|())?;
        if state.failed || state.closing {return Err(());}
        state.seek_baseline=state.samples;
        state.pacer.stop();
        if state.running {let epoch=state.epoch;state.pacer.start(epoch,self.0.clock.elapsed()).map_err(|_|())?;}
        state.interruption=None;
        Ok(())
    }
    pub fn seek_baseline(&self)->Result<u64,()> {Ok(self.0.output.lock().map_err(|_|())?.seek_baseline)}
    // The loopback helper must not acknowledge the first packet until
    // recovery has actually interrupted admission of the next one.
    #[cfg(any(test, feature = "qualification"))]
    pub fn wait_for_interrupt_fixture(&self, timeout: Duration) -> Result<(), ()> {
        let output = self.0.output.lock().map_err(|_| ())?;
        let (state, _) = self.0.wake.wait_timeout_while(output, timeout, |state| {
            state.interruption.is_none() && !state.closing && !state.failed
        }).map_err(|_| ())?;
        if state.interruption.is_some() && !state.closing && !state.failed { Ok(()) } else { Err(()) }
    }
    #[cfg(any(test, feature = "qualification"))]
    pub fn waiting_fixture(&self) -> Result<bool, ()> {
        Ok(self.0.output.lock().map_err(|_| ())?.waiting)
    }
    #[cfg(any(test, feature = "qualification"))]
    fn exhaust_fixture(&self) -> Result<(), ()> {
        self.0
            .output
            .lock()
            .map_err(|_| ())?
            .pacer
            .exhaust_fixture();
        Ok(())
    }
}
pub struct PacedSink {
    state: PcmState,
}
impl PacedSink {
    pub fn new(state: PcmState) -> Self {
        Self { state }
    }
}
impl PacedSink {
    fn helper_failure(&self)->SinkError {
        if let Ok(mut state)=self.state.0.output.lock(){state.failure=Some("helper");}
        self.fail_packet()
    }
    fn fail_packet(&self) -> SinkError {
        if let Ok(mut state) = self.state.0.output.lock() {
            state.failed = true;
            state.failure.get_or_insert("sink");
            state.running = false;
            state.pacer.stop();
            self.state.0.wake.notify_all();
        }
        self.state.notify();
        sink_error()
    }
}
fn sink_error() -> SinkError {
    SinkError::OnWrite("qualification_paced_sink_refused".into())
}
fn fail_locked(state: &mut Output, shared: &Shared) -> SinkError {
    state.failed = true;
    state.failure.get_or_insert("sink");
    state.running = false;
    state.pacer.stop();
    shared.wake.notify_all();
    shared.changed.send_replace(());
    sink_error()
}
impl Sink for PacedSink {
    fn start(&mut self) -> SinkResult<()> {
        let mut state = self.state.0.output.lock().map_err(|_| sink_error())?;
        if state.closing || state.failed || state.running || state.epoch == 0 {
            return Err(sink_error());
        }
        let epoch = state.epoch;
        if state
            .pacer
            .start(epoch, self.state.0.clock.elapsed())
            .is_err()
        {
            return Err(fail_locked(&mut state, &self.state.0));
        }
        let Some(starts) = state.starts.checked_add(1) else {
            return Err(fail_locked(&mut state, &self.state.0));
        };
        state.starts = starts;
        state.running = true;
        state.notify_pcm = true;
        state.interruption = None;
        self.state.notify();
        Ok(())
    }
    fn stop(&mut self) -> SinkResult<()> {
        let mut state = self.state.0.output.lock().map_err(|_| sink_error())?;
        if state.running {
            let Some(stops) = state.stops.checked_add(1) else {
                return Err(fail_locked(&mut state, &self.state.0));
            };
            state.stops = stops;
        }
        state.running = false;
        state.pacer.stop();
        self.state.0.wake.notify_all();
        self.state.notify();
        Ok(())
    }
    fn flush(&mut self) -> SinkResult<()> {self.state.seek_flushed().map_err(|_|sink_error())}
    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        self.write_packet(packet, converter, None)
    }
}

impl PacedSink {
    /// Only called for an established managed stream, after a broken
    /// connection accepted zero bytes of the current DATA frame. Keep the
    /// decoder and its reservation in place. Never restart a second time
    /// on this track, including across pause/resume.
    fn replace_output(
        &self, transport: &mut Transport, epoch: u64, interrupt: u64, io_epoch: u64,
    ) -> Result<bool, ()> {
        use tokio::sync::oneshot::error::TryRecvError;
        let deadline = Instant::now() + Duration::from_secs(2);
        let shared = &self.state.0;
        // A queued seek also discards the old chunk, but still needs a
        // connected sink to acknowledge FLUSH before it can publish the seek.
        let quiescing = |s: &Output| {
            s.closing || matches!(s.interruption, Some(Interruption::Quiesce | Interruption::Pause))
                || s.epoch != epoch || !s.running
        };
        let mut state = shared.output.lock().map_err(|_| ())?;
        if state.failed || state.notify_pcm || !state.helper_started || state.replacement != Replacement::Unused {
            return Err(());
        }
        state.helper_started = false;
        if quiescing(&state) { return Ok(false); }
        state.replacement = Replacement::Spent;
        let mut reply = crate::managed_audio::request_replacement().ok_or(())?;
        let helper = loop {
            if state.failed { return Err(()); }
            if quiescing(&state) { return Ok(false); }
            let left = deadline.checked_duration_since(Instant::now()).ok_or(())?;
            match reply.try_recv() {
                Ok(true) => break crate::managed_audio::ready_helper().ok_or(())?,
                Err(TryRecvError::Empty) => (),
                _ => return Err(()),
            }
            // A normal Pause or Stop wakes this wait immediately. No timer
            // runs during healthy playback or while the player is idle.
            state = shared.wake.wait_timeout(state, left.min(Duration::from_millis(10)))
                .map_err(|_| ())?.0;
        };
        state.replacement = Replacement::Starting;
        drop(state);
        let started = transport.start_until(Some(helper), io_epoch, deadline);
        let mut state = shared.output.lock().map_err(|_| ())?;
        state.replacement = Replacement::Spent;
        if quiescing(&state) {
            // Pause already fenced PCM. Give an acknowledged replacement
            // to the normal STOP path so the receiver can release SETUP.
            if state.interruption == Some(Interruption::Pause) && started.is_ok()
                && !state.closing && state.running && state.epoch == epoch && !state.failed {
                state.helper_started = true;
                return Ok(false);
            }
            // An ACK may have raced the interrupt. No media belongs to this
            // new connection and it cannot be reused after cancellation.
            transport.abandon();
            return Ok(false);
        }
        started.map_err(|_| ())?;
        state.helper_started = true;
        if state.failed { return Err(()); }
        Ok(state.interrupt_epoch == interrupt && state.interruption.is_none())
    }

    fn first_pcm(state:&mut Output)->Option<String> {
        state.timing.take().map(|(start,before,timing,load)|format!(
            "{{\"event\":\"disc_select_first_pcm_v1\",\"select_ms\":{},\"before_prepare_ms\":{},\"stop_ms\":{},\"pacer_ms\":{},\"scratch_ms\":{},\"metadata_ms\":{},\"stream_ms\":{},\"resolve_ms\":{},\"key_ms\":{},\"load_first_pcm_ms\":{},\"load_decoded_ms\":{}}}",
            start.elapsed().as_millis(),before,timing.stop_ms,state.pacer_ms,timing.scratch_ms,timing.metadata_ms,timing.stream_ms,timing.resolve_ms,timing.key_ms,load.elapsed().as_millis(),state.decoded_ms))
    }
    fn report_first_pcm(line:Option<String>) {
        if let Some(line)=line {librespot_core::disc_eprintln!("{line}");}
    }
    fn write_packet(
        &mut self,
        packet: AudioPacket,
        converter: &mut Converter,
        mut helper: Option<&mut Transport>,
    ) -> SinkResult<()> {
        let Ok(samples) = packet.samples() else {
            return Err(self.fail_packet());
        };
        let frames = pacing::packet_frames(samples).map_err(|_| self.fail_packet())?;
        if frames == 0 {
            return Ok(());
        }
        // A latched failure must terminate the decoder, including packets that
        // would otherwise be discarded by a pending Pause/Stop.
        if self.state.0.output.lock().map_err(|_|sink_error())?.failed {return Err(sink_error());}
        // Conversion/validation happens outside the state lock; no PCM is retained.
        let using_helper = helper.is_some();
        let nonzero = if using_helper { 0 } else { samples
            .iter()
            .filter(|sample| converter.to_s16(**sample) != 0)
            .count() as u64 };
        let mut state = self.state.0.output.lock().map_err(|_| sink_error())?;
        if !state.running || state.closing || state.failed {
            return Err(sink_error());
        }
        // A decoder may have passed command polling before Pause/Stop was
        // queued. A new packet then sees the new interrupt epoch but a stopped
        // pacer. This is normal admission cancellation, not a sink failure.
        if state.interruption.is_some() {
            return Ok(());
        }
        if state.notify_pcm {
            if let Some((_,_,_,load))=state.timing.as_ref() {state.decoded_ms=load.elapsed().as_millis()as u64;}
        }
        let epoch = state.epoch;
        let interrupt_epoch = state.interrupt_epoch;
        let io_epoch = self.state.0.io.epoch();
        let plan = match state
            .pacer
            .reserve(epoch, frames, self.state.0.clock.elapsed())
        {
            Ok(plan) => plan,
            Err(_) => return Err(fail_locked(&mut state, &self.state.0)),
        };
        let wait_started=Instant::now();
        loop {
            if state.failed {return Err(sink_error());}
            if !state.running
                || state.closing
                || state.epoch != epoch
                || state.interrupt_epoch != interrupt_epoch
            {
                state.waiting = false;
                return if state.closing && !using_helper {Err(sink_error())} else {Ok(())};
            }
            let now = self.state.0.clock.elapsed();
            if now >= plan.deadline() {
                state.waiting = false;
                break;
            }
            let wait = plan.deadline() - now;
            // Condvar releases the mutex while waiting: STATUS/control are never blocked by pacing.
            state.waiting = true;
            let result = self
                .state
                .0
                .wake
                .wait_timeout(state, wait)
                .map_err(|_| sink_error())?;
            state = result.0;
        }
        if state.notify_pcm {state.pacer_ms=wait_started.elapsed().as_millis()as u64;}
        // Keep socket I/O outside the output mutex so STATUS and cancellation stay responsive.
        drop(state);
        if let Some(transport) = helper.as_mut() {
            let mut bytes = [0u8; audio_transport::PCM_BYTES];
            for chunk in samples.chunks(audio_transport::PCM_BYTES / 2) {
                { let observed=self.state.0.output.lock().map_err(|_|sink_error())?;
                  if observed.failed {return Err(sink_error());}
                  if observed.closing || observed.epoch!=epoch || observed.interrupt_epoch!=interrupt_epoch {return Ok(());} }
                let mut chunk_nonzero=0u64;
                for (sample, encoded) in chunk.iter().zip(bytes.chunks_exact_mut(2)) {
                    let value=converter.to_s16(*sample);
                    chunk_nonzero+=u64::from(value!=0);
                    encoded.copy_from_slice(&value.to_le_bytes());
                }
                let payload = &bytes[..chunk.len() * 2];
                let sent = match transport.send_media(payload, io_epoch) {
                    Ok(()) => true,
                    Err(audio_transport::DataFailure::ManagedPeerGoneBeforeWrite) => {
                        match self.replace_output(transport, epoch, interrupt_epoch, io_epoch) {
                            Ok(false) => return Ok(()),
                            Ok(true) => transport.send_epoch(audio_transport::DATA, payload, io_epoch).is_ok(),
                            Err(()) => false,
                        }
                    }
                    Err(audio_transport::DataFailure::Fatal) => false,
                };
                if !sent {
                    if self
                        .state
                        .0
                        .output
                        .lock()
                        .map_err(|_| sink_error())?
                        .closing
                    {
                        return Ok(());
                    }
                    return Err(self.helper_failure());
                }
                // DATA is counted after its exact ACK even when a normal control
                // arrived during that exchange. Never send another chunk afterward.
                let mut observed=self.state.0.output.lock().map_err(|_|sink_error())?;
                if observed.epoch!=epoch || observed.failed {return Err(sink_error());}
                let Some(total)=observed.samples.checked_add(chunk.len() as u64) else {return Err(fail_locked(&mut observed,&self.state.0));};
                let Some(positive)=observed.nonzero.checked_add(chunk_nonzero) else {return Err(fail_locked(&mut observed,&self.state.0));};
                let diagnostic=if observed.notify_pcm {observed.notify_pcm=false;self.state.notify();Self::first_pcm(&mut observed)}else{None};
                observed.samples=total;observed.nonzero=positive;
                let interrupted=observed.closing || observed.interrupt_epoch!=interrupt_epoch;
                drop(observed);
                Self::report_first_pcm(diagnostic);
                if interrupted {return Ok(());}
            }
        }
        let mut state = self.state.0.output.lock().map_err(|_| sink_error())?;
        if state.failed {return Err(sink_error());}
        if !state.running
            || state.closing
            || state.epoch != epoch
            || state.interrupt_epoch != interrupt_epoch
        {
            return Ok(());
        }
        let Some(total) = (if using_helper {Some(state.samples)} else {state.samples.checked_add(samples.len() as u64)}) else {
            return Err(fail_locked(&mut state, &self.state.0));
        };
        let Some(positive) = (if using_helper {Some(state.nonzero)} else {state.nonzero.checked_add(nonzero)}) else {
            return Err(fail_locked(&mut state, &self.state.0));
        };
        if state
            .pacer
            .commit(plan, self.state.0.clock.elapsed())
            .is_err()
        {
            return Err(fail_locked(&mut state, &self.state.0));
        }
        let first = state.notify_pcm;
        state.notify_pcm = false;
        state.samples = total;
        state.nonzero = positive;
        let diagnostic=if first {self.state.notify();Self::first_pcm(&mut state)}else{None};
        drop(state);
        Self::report_first_pcm(diagnostic);
        Ok(())
    }
}

/// Production output. Every DATA chunk requires the matching v2 helper ACK.
struct HelperSink {
    paced: PacedSink,
    transport: Transport,
}
impl HelperSink {
    fn new(state: PcmState, path: std::path::PathBuf) -> Self {
        Self {
            transport: Transport::new(path, state.0.io.clone()),
            paced: PacedSink::new(state),
        }
    }
}
impl HelperSink {
    fn finish_wait(&self,target:Instant,work_end:Instant,epoch:u64,interrupt_epoch:u64)->SinkResult<bool> {
        let mut state=self.paced.state.0.output.lock().map_err(|_|sink_error())?;
        loop {
            let now=Instant::now();
            if now>=work_end {state.waiting=false;return Err(sink_error());}
            if state.closing || state.interruption.is_some() || !state.running
                || state.epoch!=epoch || state.interrupt_epoch!=interrupt_epoch {
                state.waiting=false;return Ok(false);
            }
            if state.failed {state.waiting=false;return Err(sink_error());}
            if now>=target {state.waiting=false;return Ok(true);}
            state.waiting=true;
            state=self.paced.state.0.wake.wait_timeout(state,
                target.min(work_end).saturating_duration_since(now))
                .map_err(|_|sink_error())?.0;
        }
    }
    fn finish_with_end(&mut self,end:Instant)->SinkResult<()> {
        let result=self.finish_until(end);
        if result.is_err() {self.transport.abandon();return Err(self.paced.fail_packet());}
        result
    }
    fn finish_until(&mut self,end:Instant)->SinkResult<()> {
        if !self.transport.is_started() {return self.paced.stop();}
        // Reserve one complete unchanged Transport exchange before every DATA and
        // STOP admission. No existing 750ms operation can extend the whole end.
        let work_end=end.checked_sub(EOS_EXCHANGE_RESERVE).ok_or_else(sink_error)?;
        let (epoch,interrupt_epoch)={
            let state=self.paced.state.0.output.lock().map_err(|_|sink_error())?;
            (state.epoch,state.interrupt_epoch)
        };
        let io_epoch=self.paced.state.0.io.epoch();
        let mut pacing=Pacer::persistent();
        pacing.start(epoch,self.paced.state.0.clock.elapsed()).map_err(|_|sink_error())?;
        let silence=[0u8;EOS_PACKET_FRAMES as usize*4];
        for _ in 0..EOS_PACKETS {
            let plan=pacing.reserve(epoch,EOS_PACKET_FRAMES,self.paced.state.0.clock.elapsed()).map_err(|_|sink_error())?;
            if !self.finish_wait(self.paced.state.0.clock+plan.deadline(),work_end,epoch,interrupt_epoch)? {
                if Instant::now()>=work_end {return Err(sink_error());}
                return self.stop(); // Existing command/closing path; no added playout wait.
            }
            if self.transport.send_epoch(audio_transport::DATA,&silence,io_epoch).is_err() {
                let closing=self.paced.state.0.output.lock().map_err(|_|sink_error())?.closing;
                if closing {return self.stop();}
                return Err(self.paced.helper_failure());
            }
            // The fixture counts only a matching DATA ACK, independently of real PCM.
            #[cfg(any(test, feature = "qualification"))]
            {
                let mut counted=EOS_SYNTHETIC_FRAMES.lock().map_err(|_|sink_error())?;
                *counted=counted.checked_add(EOS_PACKET_FRAMES).ok_or_else(sink_error)?;
            }
            pacing.commit(plan,self.paced.state.0.clock.elapsed()).map_err(|_|sink_error())?;
        }
        if !self.finish_wait(Instant::now()+EOS_PLAYOUT,work_end,epoch,interrupt_epoch)? {
            return self.stop();
        }
        // This is a bounded playout opportunity, never an output/drain witness.
        if Instant::now()>=work_end {return Err(sink_error());}
        self.stop()
    }
}
#[derive(Clone, Copy)]
enum HelperStartFailure { Unavailable, Transport, OutputLock, Paced }
fn helper_start_failure_line(stage: HelperStartFailure, error: Option<&std::io::Error>) -> String {
    use std::io::ErrorKind;
    let stage = match stage {
        HelperStartFailure::Unavailable => "helper_unavailable",
        HelperStartFailure::Transport => "transport_start",
        HelperStartFailure::OutputLock => "output_lock",
        HelperStartFailure::Paced => "paced_start",
    };
    let kind = match error.map(std::io::Error::kind) {
        None => "none",
        Some(ErrorKind::NotFound) => "not_found",
        Some(ErrorKind::PermissionDenied) => "permission_denied",
        Some(ErrorKind::ConnectionRefused) => "connection_refused",
        Some(ErrorKind::ConnectionReset) => "connection_reset",
        Some(ErrorKind::ConnectionAborted) => "connection_aborted",
        Some(ErrorKind::NotConnected) => "not_connected",
        Some(ErrorKind::AlreadyExists) => "already_exists",
        Some(ErrorKind::WouldBlock) => "would_block",
        Some(ErrorKind::InvalidInput) => "invalid_input",
        Some(ErrorKind::InvalidData) => "invalid_data",
        Some(ErrorKind::TimedOut) => "timed_out",
        Some(ErrorKind::Interrupted) => "interrupted",
        Some(ErrorKind::UnexpectedEof) => "unexpected_eof",
        Some(ErrorKind::BrokenPipe) => "broken_pipe",
        Some(ErrorKind::Unsupported) => "unsupported",
        Some(ErrorKind::OutOfMemory) => "out_of_memory",
        Some(ErrorKind::Other) => "other",
        Some(_) => "other_kind",
    };
    let errno = error.and_then(std::io::Error::raw_os_error)
        .map_or_else(|| "null".to_owned(), |n| n.to_string());
    format!("{{\"event\":\"disc_helper_start_failure_v1\",\"stage\":\"{stage}\",\"io_kind\":\"{kind}\",\"io_errno\":{errno}}}\n")
}
fn helper_start_failure(stage: HelperStartFailure, error: Option<&std::io::Error>) {
    if std::env::var_os("DISC_PLAYBACK_DIAGNOSTIC").as_deref() != Some(std::ffi::OsStr::new("1")) { return; }
    let line = helper_start_failure_line(stage, error);
    if line.len() <= 256 { librespot_core::disc_eprintln!("{}",line.trim_end_matches('\n')); }
}

impl Sink for HelperSink {
    fn start(&mut self) -> SinkResult<()> {
        let helper = if crate::service_config::settings().is_some_and(|s| s.manage_audio_helper) {
            Some(crate::managed_audio::ready_helper().ok_or_else(|| {
                helper_start_failure(HelperStartFailure::Unavailable, None);
                self.paced.helper_failure()
            })?)
        } else {
            None
        };
        if let Err(error) = self.transport.start_for(helper) {
            helper_start_failure(HelperStartFailure::Transport, Some(&error));
            return Err(self.paced.helper_failure());
        }
        self.paced.state.0.output.lock().map_err(|_| {
            helper_start_failure(HelperStartFailure::OutputLock, None);
            sink_error()
        })?.helper_started=true;
        self.paced.start().map_err(|error| {
            helper_start_failure(HelperStartFailure::Paced, None);
            error
        })
    }
    fn stop(&mut self) -> SinkResult<()> {
        let closing = self
            .paced
            .state
            .0
            .output
            .lock()
            .map_err(|_| sink_error())?
            .closing;
        if closing {
            self.transport.abandon();
            return self.paced.stop();
        }
        if !self.transport.is_started() {
            return self.paced.stop();
        }
        if self.transport.send(audio_transport::STOP, &[]).is_err() {
            return Err(self.paced.helper_failure());
        }
        {
            let mut output=self.paced.state.0.output.lock().map_err(|_|sink_error())?;
            output.helper_stops=output.helper_stops.checked_add(1).ok_or_else(sink_error)?;
            output.helper_started=false;
        }
        self.paced.stop()
    }
    fn finish(&mut self) -> SinkResult<()> {
        self.finish_with_end(Instant::now()+EOS_FINISH_CAP)
    }
    fn flush(&mut self) -> SinkResult<()> {
        if self.transport.send(audio_transport::FLUSH, &[]).is_err() {
            return Err(self.paced.helper_failure());
        }
        self.paced.state.seek_flushed().map_err(|_|self.paced.fail_packet())
    }
    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        self.paced
            .write_packet(packet, converter, Some(&mut self.transport))
    }
}

/// No handler or callback receives an Arc<Player>; the sole owning Arc stays here.
pub struct NativeOwner {
    permit:Option<PlayerPermit>,
    player: Option<Arc<Player>>,
    session: Option<Session>,
    output: PcmState,
    recovery_stop: bool,
}
impl NativeOwner {
    pub fn player(&self) -> Result<&Player, ()> {
        if !self.alive_and_sole_owner() {
            return Err(());
        }
        self.player.as_deref().ok_or(())
    }
    pub fn new(session: Session, output: PcmState) -> Self {
        let helper=crate::service_config::settings().filter(|s|!s.discard_audio).map(|s|s.audio_socket.clone());
        Self::new_inner(session,output,helper)
    }
    #[cfg(any(test, feature = "qualification"))]
    pub fn new_helper_fixture(session: Session, output: PcmState, path: std::path::PathBuf) -> crate::Result<Self> {
        crate::host_only(true)?;
        Ok(Self::new_inner(session,output,Some(path)))
    }
    fn new_inner(session: Session, output: PcmState, helper: Option<std::path::PathBuf>) -> Self {
        let refused = |output: PcmState| {
            let _ = output.latch_failure();
            Self { permit: None, player: None, session: None, output, recovery_stop: false }
        };
        let Some(permit) = PlayerPermit::acquire() else { return refused(output); };
        let sink = output.clone();
        let Ok(player) = Player::new(
            PlayerConfig {
                bitrate: crate::playback::PREFERRED_BITRATE,
                gapless: false,
                normalisation: false,
                passthrough: false,
                ditherer: None,
                position_update_interval: None,
                ..Default::default()
            },
            session.clone(),
            Box::new(NoOpVolume),
            move || match helper {
                Some(path) => Box::new(HelperSink::new(sink,path)) as Box<dyn Sink>,
                _ => Box::new(PacedSink::new(sink)) as Box<dyn Sink>,
            },
        ) else { return refused(output); };
        Self {
            permit:Some(permit),
            player: Some(player),
            session: Some(session),
            output,
            recovery_stop: false,
        }
    }
    pub fn alive_and_sole_owner(&self) -> bool {
        self.player
            .as_ref()
            .is_some_and(|p| Arc::strong_count(p) == 1 && !p.is_invalid())
    }
    pub fn recovery_stop(&mut self) -> Result<tokio::sync::oneshot::Receiver<Result<(), ()>>, ()> {
        if !self.session.as_ref().is_some_and(Session::is_invalid)
            || !self.player.as_ref().is_some_and(|p| Arc::strong_count(p)==1)
            || self.output.snapshot()?.3 || self.output.recovery_status()?.0 { return Err(()); }
        self.output.interrupt()?;
        let completion=self.player.as_ref().ok_or(())?.stop_with_completion();
        self.recovery_stop=false;
        Ok(completion)
    }
    pub fn confirm_recovery_stop(&mut self) -> Result<(), ()> {
        let output=self.output.snapshot()?;let helper=self.output.recovery_status()?;
        if output.2 || output.3 || helper.0 || helper.1 {return Err(());}
        self.recovery_stop=true;Ok(())
    }
    // Cleanup-only route: an active Session invalidation was positively observed
    // before service shutdown. Never use this to admit a native command.
    pub fn begin_close_invalidated(mut self) -> Result<ClosingOwner, ()> {
        if !self.recovery_stop || !self.session.as_ref().is_some_and(Session::is_invalid)
            || !self.player.as_ref().is_some_and(|p| Arc::strong_count(p) == 1)
            || self.output.snapshot()?.2 || self.output.snapshot()?.3
            || self.output.recovery_status()?.0 || self.output.recovery_status()?.1 {
            return Err(());
        }
        self.start_join()
    }
    // Playback-only retirement: the catalog owns the shared Session lifecycle.
    // A failed/ended Player can still be the sole owner and must be joined.
    pub fn begin_close_playback(&mut self) -> Result<ClosingOwner, ()> {
        // Capacity refusal never constructed a Player or acquired a permit.
        // Retire that failed placeholder so the next Select can try again.
        if self.player.is_none() && self.permit.is_none() {return Ok(ClosingOwner::empty());}
        if !self.player.as_ref().is_some_and(|p|Arc::strong_count(p)==1) {return Err(());}
        drop(self.session.take()); // Keep the shared catalog session active.
        self.start_join()
    }
    pub fn begin_close(mut self) -> Result<ClosingOwner, ()> {
        if self.player.is_none() && self.permit.is_none() {return Ok(ClosingOwner::empty());}
        if !self.alive_and_sole_owner() {
            return Err(());
        }
        self.start_join()
    }

    fn start_join(&mut self) -> Result<ClosingOwner, ()> {
        self.output.closing()?;
        self.disconnect()
    }

    fn disconnect(&mut self) -> Result<ClosingOwner, ()> {
        let player = Arc::try_unwrap(self.player.take().ok_or(())?).map_err(|_| ())?;
        player.stop();
        let cleanup = player.into_shutdown_handle().ok_or(())?;
        Ok(ClosingOwner {
            permit:self.permit.take(),
            cleanup: Some(cleanup),
            session: self.session.take(),
            joined: false,
        })
    }
}
impl Drop for NativeOwner {
    fn drop(&mut self) {
        let _ = self.output.closing();
        if self.player.is_some() {
            // The same unfinished-join policy applies to an abandoned owner.
            drop(self.disconnect());
        }
        if let Some(session) = self.session.take() { session.shutdown(); }
    }
}
pub struct ClosingOwner {
    permit:Option<PlayerPermit>,
    cleanup: Option<JoinHandle<()>>,
    session: Option<Session>,
    joined: bool,
}
impl ClosingOwner {
    fn empty()->Self {Self{permit:None,cleanup:None,session:None,joined:true}}
    pub fn poll(&mut self) -> Result<bool, ()> {
        if self.joined {
            return Ok(true);
        }
        if !self.cleanup.as_ref().is_some_and(JoinHandle::is_finished) {
            return Ok(false);
        }
        self.cleanup.take().ok_or(())?.join().map_err(|_| ())?;
        self.joined = true;
        self.permit.take();
        if let Some(session) = self.session.take() {
            session.shutdown();
        }
        Ok(true)
    }
    #[cfg(any(test, feature = "qualification"))]
    pub fn held_fixture(release: Arc<(Mutex<bool>, Condvar)>) -> Self {
        let permit=PlayerPermit::acquire().expect("fixture player capacity");
        let cleanup = std::thread::spawn(move || {
            let (lock, wake) = &*release;
            let mut ready = lock.lock().expect("fixture_lock");
            while !*ready {
                ready = wake.wait(ready).expect("fixture_wait");
            }
        });
        Self {
            permit:Some(permit),
            cleanup: Some(cleanup),
            session: None,
            joined: false,
        }
    }
}
struct PendingJoin {
    worker: JoinHandle<()>,
    session: Option<Session>,
    permit: Option<PlayerPermit>,
}

impl PendingJoin {
    fn finish(self) {
        let _ = self.worker.join();
        if let Some(session) = self.session { session.shutdown(); }
        drop(self.permit);
    }

    fn retire(self) {
        // Transfer ownership only after spawn succeeds. Capturing the permit
        // inside a refused spawn would release it while the decoder still runs.
        let (tx, rx) = std::sync::mpsc::sync_channel::<Self>(1);
        let _ = std::thread::Builder::new().name("disc-player-reaper".into()).spawn(move || {
            if let Ok(join) = rx.recv() { join.finish(); }
        });
        if let Err(std::sync::mpsc::SendError(join)) = tx.send(self) {
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    while !join.worker.is_finished() {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    join.finish();
                });
            } else {
                join.finish();
            }
        }
    }
}

impl Drop for ClosingOwner {
    fn drop(&mut self) {
        if let Some(worker) = self.cleanup.take() {
            PendingJoin { worker, session: self.session.take(), permit: self.permit.take() }.retire();
        } else if let Some(session) = self.session.take() {
            session.shutdown();
        }
    }
}

#[cfg(any(test, feature = "qualification"))]
pub fn sink_fixtures() -> Result<u32, ()> {
    let mut checks = 0;
    let mut check = |v: bool| {
        checks += 1;
        if v { Ok(()) } else { Err(()) }
    };
    let state = PcmState::new();
    state.begin_epoch(1)?;
    let mut sink = PacedSink::new(state.clone());
    let mut converter = Converter::new(None);
    check(
        sink.write(AudioPacket::Samples(vec![0.25; 882]), &mut converter)
            .is_err(),
    )?;
    sink.start().map_err(|_| ())?;
    let before = Instant::now();
    sink.write(AudioPacket::Samples(vec![0.25; 882]), &mut converter)
        .map_err(|_| ())?;
    check(before.elapsed() >= Duration::from_millis(9))?;
    check(state.snapshot()?.0 == 882 && state.snapshot()?.1 > 0)?;
    check(state.begin_epoch(2).is_err())?;
    sink.stop().map_err(|_| ())?;
    let frozen = state.snapshot()?.0;
    std::thread::sleep(Duration::from_millis(15));
    check(state.snapshot()?.0 == frozen)?;
    check(
        sink.write(AudioPacket::Samples(vec![0.25; 882]), &mut converter)
            .is_err(),
    )?;
    sink.start().map_err(|_| ())?;
    let before = Instant::now();
    sink.write(AudioPacket::Samples(vec![0.25; 882]), &mut converter)
        .map_err(|_| ())?;
    check(before.elapsed() >= Duration::from_millis(9))?;
    check(state.snapshot()?.0 == 1764)?;
    sink.stop().map_err(|_| ())?;
    state.begin_epoch(2)?;
    check(state.snapshot()?.0 == 0)?;
    sink.start().map_err(|_| ())?;
    check(
        sink.write(AudioPacket::Samples(vec![f64::NAN, 0.0]), &mut converter)
            .is_err(),
    )?;
    check(
        sink.write(AudioPacket::Samples(vec![0.0]), &mut converter)
            .is_err(),
    )?;
    check(
        sink.write(AudioPacket::Samples(vec![0.0; 8194]), &mut converter)
            .is_err(),
    )?;
    sink.stop().map_err(|_| ())?;
    state.closing()?;
    check(sink.start().is_err())?;
    // Explicit boundary injection exercises the real reserve failure without a 120-second fixture.
    let state = PcmState::new();
    state.begin_epoch(1)?;
    let mut sink = PacedSink::new(state.clone());
    sink.start().map_err(|_| ())?;
    state.exhaust_fixture()?;
    check(
        sink.write(AudioPacket::Samples(vec![0.25; 2]), &mut converter)
            .is_err(),
    )?;
    check(state.snapshot()?.3 && !state.snapshot()?.2 && state.snapshot()?.0 == 0)?;
    sink.stop().map_err(|_| ())?;
    check(sink.start().is_err())?;
    // A separate sink blocks on pacing; main can acquire state and cancel it during the wait.
    let state = PcmState::new();
    state.begin_epoch(1)?;
    let mut sink = PacedSink::new(state.clone());
    sink.start().map_err(|_| ())?;
    let producer = std::thread::spawn(move || {
        sink.write(
            AudioPacket::Samples(vec![0.25; 8192]),
            &mut Converter::new(None),
        )
        .is_err()
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while !state.waiting_fixture()? {
        if Instant::now() > deadline {
            return Err(());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let interrupted = Instant::now();
    state.closing()?;
    check(interrupted.elapsed() < Duration::from_millis(250))?;
    check(producer.join().map_err(|_| ())?)?;
    check(state.snapshot()?.0 == 0)?;
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let mut held = ClosingOwner::held_fixture(release.clone());
    check(!held.poll()?)?;
    std::thread::sleep(Duration::from_millis(5));
    check(!held.poll()?)?;
    *release.0.lock().map_err(|_| ())? = true;
    release.1.notify_all();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !held.poll()? {
        if Instant::now() > deadline {
            return Err(());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    check(held.poll()?)?;
    Ok(checks)
}

/// Actual helper Sink admission checks against a private synthetic DSCP v2 peer.
/// Never opens ALSA or retains PCM outside the fixed-size framing buffer.
#[cfg(any(test, feature = "qualification"))]
pub fn helper_fixture_checks() -> std::io::Result<u32> {
    use std::{fs, io::{Read,Write}, os::unix::{fs::{DirBuilderExt,PermissionsExt},net::UnixListener}, sync::atomic::{AtomicU32,Ordering}};
    static SERIAL:AtomicU32=AtomicU32::new(0);
    let bad=||std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut checks=0u32;
    for wrong_ack in [false,true] {
        let directory=std::env::temp_dir().join(format!("disc-sink-fixture-{}-{}",std::process::id(),SERIAL.fetch_add(1,Ordering::SeqCst)));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let path=directory.join("audio.sock");let listener=UnixListener::bind(&path)?;
        fs::set_permissions(&path,fs::Permissions::from_mode(0o600))?;
        let helper=std::thread::spawn(move ||->std::io::Result<()> {
            listener.set_nonblocking(true)?;
            let deadline=Instant::now()+Duration::from_secs(2);
            let mut stream=loop {match listener.accept() {Ok((s,_))=>break s,Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{if Instant::now()>=deadline {return Err(std::io::ErrorKind::TimedOut.into());}std::thread::yield_now();},Err(e)=>return Err(e)}};
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;stream.set_write_timeout(Some(Duration::from_secs(2)))?;
            for (op,length) in [(audio_transport::START,8),(audio_transport::DATA,8),(audio_transport::STOP,0)] {
                let mut header=[0u8;12];stream.read_exact(&mut header)?;
                if header!=audio_transport::header(op,length) {return Err(std::io::ErrorKind::InvalidData.into());}
                let mut payload=[0u8;8];stream.read_exact(&mut payload[..length])?;
                if op==audio_transport::DATA&&payload!=[255,127,0,128,255,127,0,128] {return Err(std::io::ErrorKind::InvalidData.into());}
                stream.write_all(&audio_transport::header(if wrong_ack&&op==audio_transport::DATA {audio_transport::STOP|0x80}else{op|0x80},0))?;
                if wrong_ack&&op==audio_transport::DATA {break;}
            }
            Ok(())
        });
        let state=PcmState::new();
        let result=(|| {
            state.begin_epoch(1).map_err(|_|bad())?;
            let mut sink=HelperSink::new(state.clone(),path.clone());sink.start().map_err(|_|bad())?;
            if state.snapshot().map_err(|_|bad())?.0!=0 {return Err(bad());}
            let written=sink.write(AudioPacket::Samples(vec![1.0,-1.0,1.0,-1.0]),&mut Converter::new(None));
            let observed=state.snapshot().map_err(|_|bad())?;
            if wrong_ack {if written.is_ok()||observed.0!=0||!observed.3||state.failure_reason()!=Some("helper") {return Err(bad());}}
            else {written.map_err(|_|bad())?;if observed.0!=4||observed.1!=4||!observed.2||observed.3 {return Err(bad());}sink.stop().map_err(|_|bad())?;if state.snapshot().map_err(|_|bad())?.2 {return Err(bad());}}
            Ok(())
        })();
        let joined=helper.join().map_err(|_|bad());
        let removed=fs::remove_file(&path).and_then(|_|fs::remove_dir(&directory));
        result?;joined??;removed?;checks+=3;
    }
    let checks=checks.checked_add(helper_control_fixture_checks()?).ok_or_else(bad)?;
    checks.checked_add(helper_partial_ack_fixture_checks()?).ok_or_else(bad)
}

/// Normal control during a delayed DATA ACK remains graceful; close interrupts it.
#[cfg(any(test, feature = "qualification"))]
pub fn helper_control_fixture_checks()->std::io::Result<u32> {
    use std::{fs, io::{Read,Write}, os::unix::{fs::{DirBuilderExt,PermissionsExt},net::UnixListener}, sync::{mpsc,atomic::{AtomicU32,Ordering}}};
    static SERIAL:AtomicU32=AtomicU32::new(0);
    let bad=||std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut checks=0u32;
    for (persistent, closing) in [(false,false),(false,true),(true,false),(true,true)] {
        let directory=std::env::temp_dir().join(format!("disc-control-fixture-{}-{}",std::process::id(),SERIAL.fetch_add(1,Ordering::SeqCst)));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let path=directory.join("audio.sock");let listener=UnixListener::bind(&path)?;fs::set_permissions(&path,fs::Permissions::from_mode(0o600))?;
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);
        let helper=std::thread::spawn(move ||->std::io::Result<()> {
            listener.set_nonblocking(true)?;
            for epoch in 0..if closing {1}else{2} {
                let deadline=Instant::now()+Duration::from_secs(2);
                let mut stream=loop {match listener.accept(){Ok((s,_))=>break s,Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{if Instant::now()>=deadline{return Err(std::io::ErrorKind::TimedOut.into());}std::thread::yield_now();},Err(e)=>return Err(e)}};
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;stream.set_write_timeout(Some(Duration::from_secs(2)))?;
                let mut h=[0u8;12];let mut payload=[0u8;8];stream.read_exact(&mut h)?;stream.read_exact(&mut payload)?;
                if h!=audio_transport::header(audio_transport::START,8) {return Err(std::io::ErrorKind::InvalidData.into());}
                stream.write_all(&audio_transport::header(audio_transport::START|0x80,0))?;
                stream.read_exact(&mut h)?;stream.read_exact(&mut payload)?;
                if h!=audio_transport::header(audio_transport::DATA,8) {return Err(std::io::ErrorKind::InvalidData.into());}
                if epoch==0 {ready_tx.send(()).map_err(|_|std::io::ErrorKind::BrokenPipe)?;std::thread::sleep(Duration::from_millis(100));}
                if closing {
                    let mut extra=[0u8;1];if stream.read(&mut extra)?!=0 {return Err(std::io::ErrorKind::InvalidData.into());}break;
                }
                stream.write_all(&audio_transport::header(audio_transport::DATA|0x80,0))?;
                stream.read_exact(&mut h)?;if h!=audio_transport::header(audio_transport::STOP,0) {return Err(std::io::ErrorKind::InvalidData.into());}
                stream.write_all(&audio_transport::header(audio_transport::STOP|0x80,0))?;
            }
            Ok(())
        });
        let state=PcmState::new();
        let result=(|| {
            // Exercise both policies without installing/changing global settings.
            state.0.output.lock().map_err(|_|bad())?.pacer = if persistent {Pacer::persistent()} else {Pacer::default()};
            state.begin_epoch(1).map_err(|_|bad())?;let mut sink=HelperSink::new(state.clone(),path.clone());sink.start().map_err(|_|bad())?;
            let writer=std::thread::spawn(move || {let result=sink.write(AudioPacket::Samples(vec![1.0,-1.0,1.0,-1.0]),&mut Converter::new(None));(sink,result)});
            let announced=ready_rx.recv_timeout(Duration::from_secs(2)).is_ok();let began=Instant::now();
            let interrupted=if closing {state.closing()}else{state.interrupt()};
            let (mut sink,written)=writer.join().map_err(|_|bad())?;interrupted.map_err(|_|bad())?;written.map_err(|_|bad())?;
            if !announced || began.elapsed()>Duration::from_millis(600) {return Err(bad());}
            let observed=state.snapshot().map_err(|_|bad())?;
            if observed.3 || (closing&&observed.0!=0) || (!closing&&observed.0!=4) {return Err(bad());}
            if !closing {
                // Deterministic reproduction: another decoded packet arrives
                // AFTER interrupt but BEFORE the native Pause/Stop is consumed.
                // The peer expects STOP next, so any extra DATA fails its check.
                sink.write(AudioPacket::Samples(vec![0.25;8192]),&mut Converter::new(None)).map_err(|_|bad())?;
                checks=checks.checked_add(1).ok_or_else(bad)?;
                if state.snapshot().map_err(|_|bad())?!=observed {return Err(bad());}
                checks=checks.checked_add(1).ok_or_else(bad)?;
            }
            sink.stop().map_err(|_|bad())?;
            if !closing {
                let stopped=state.snapshot().map_err(|_|bad())?;
                if stopped.2||stopped.3||stopped.5!=1 {return Err(bad());}
                checks=checks.checked_add(1).ok_or_else(bad)?;
                sink.start().map_err(|_|bad())?;sink.write(AudioPacket::Samples(vec![1.0,-1.0,1.0,-1.0]),&mut Converter::new(None)).map_err(|_|bad())?;
                let resumed=state.snapshot().map_err(|_|bad())?;if resumed.0!=8||resumed.1!=8||!resumed.2||resumed.3||resumed.4!=2 {return Err(bad());}sink.stop().map_err(|_|bad())?;
            }
            Ok(())
        })();
        let joined=helper.join().map_err(|_|bad());let removed=fs::remove_file(&path).and_then(|_|fs::remove_dir(&directory));
        result?;joined??;removed?;checks+=3;
    }
    Ok(checks)
}

/// Acknowledged chunks survive a later packet failure; unacknowledged PCM never admits.
#[cfg(any(test, feature = "qualification"))]
pub fn helper_partial_ack_fixture_checks()->std::io::Result<u32> {
    use std::{fs,io::{Read,Write},os::unix::{fs::{DirBuilderExt,PermissionsExt},net::UnixListener},sync::atomic::{AtomicU32,Ordering}};
    static SERIAL:AtomicU32=AtomicU32::new(0);
    let bad=||std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut checks=0u32;
    for eof in [false,true] {
        let directory=std::env::temp_dir().join(format!("disc-partial-ack-fixture-{}-{}",std::process::id(),SERIAL.fetch_add(1,Ordering::SeqCst)));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let path=directory.join("audio.sock");let listener=UnixListener::bind(&path)?;
        fs::set_permissions(&path,fs::Permissions::from_mode(0o600))?;
        let helper=std::thread::spawn(move ||->std::io::Result<()> {
            listener.set_nonblocking(true)?;
            let deadline=Instant::now()+Duration::from_secs(2);
            let mut stream=loop {match listener.accept(){Ok((s,_))=>break s,Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{if Instant::now()>=deadline{return Err(std::io::ErrorKind::TimedOut.into());}std::thread::yield_now();},Err(e)=>return Err(e)}};
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;stream.set_write_timeout(Some(Duration::from_secs(2)))?;
            let mut h=[0u8;12];let mut format=[0u8;8];
            stream.read_exact(&mut h)?;stream.read_exact(&mut format)?;
            if h!=audio_transport::header(audio_transport::START,8)||format!=[0x44,0xac,0,0,2,0,1,0] {return Err(std::io::ErrorKind::InvalidData.into());}
            stream.write_all(&audio_transport::header(audio_transport::START|0x80,0))?;
            let mut bytes=[0u8;audio_transport::PCM_BYTES];
            for chunk in 0..2 {
                stream.read_exact(&mut h)?;stream.read_exact(&mut bytes)?;
                if h!=audio_transport::header(audio_transport::DATA,audio_transport::PCM_BYTES)||bytes.chunks_exact(2).any(|sample|sample!=[0,32]) {return Err(std::io::ErrorKind::InvalidData.into());}
                if chunk==0 {stream.write_all(&audio_transport::header(audio_transport::DATA|0x80,0))?;}
                else if eof {return Ok(());}
                else {stream.write_all(&audio_transport::header(audio_transport::STOP|0x80,0))?;}
            }
            // The failed second ACK closes the transport; neither remaining DATA
            // chunk nor an invented STOP exchange may follow.
            let mut extra=[0u8;1];
            match stream.read(&mut extra) {Ok(0)=>Ok(()),Err(e) if e.kind()==std::io::ErrorKind::ConnectionReset=>Ok(()),_=>Err(std::io::ErrorKind::InvalidData.into())}
        });
        let state=PcmState::new();
        let result=(|| {
            state.begin_epoch(1).map_err(|_|bad())?;let mut sink=HelperSink::new(state.clone(),path.clone());sink.start().map_err(|_|bad())?;
            let written=sink.write(AudioPacket::Samples(vec![0.25;8192]),&mut Converter::new(None));
            if written.is_ok() {return Err(bad());}
            let observed=state.snapshot().map_err(|_|bad())?;
            if observed.0!=2048||observed.1!=2048||!observed.3||observed.2 {return Err(bad());}
            if state.0.output.lock().map_err(|_|bad())?.pacer.admitted_frames()!=0 {return Err(bad());}
            Ok(())
        })();
        let joined=helper.join().map_err(|_|bad());let removed=fs::remove_file(&path).and_then(|_|fs::remove_dir(&directory));
        result?;joined??;removed?;checks+=3;
    }
    Ok(checks)
}

/// Real externally owned helper qualification: explicit DSCP v2 discard peer only.
/// The launcher owns/joins that helper and proves its --discard invocation; this
/// function starts no process, creates no PCM files and performs no authentication.
#[cfg(any(test, feature = "qualification"))]
pub fn external_helper_fixture_checks(path:&std::path::Path)->std::io::Result<u32> {
    let bad=||std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut checks=0u32;
    let mut check=|valid:bool|->std::io::Result<()> {
        if !valid {return Err(bad());}
        checks=checks.checked_add(1).ok_or_else(bad)?;Ok(())
    };
    let state=PcmState::new();state.begin_epoch(1).map_err(|_|bad())?;
    let initial=state.snapshot().map_err(|_|bad())?;
    check(initial.0==0&&initial.1==0&&!initial.2&&!initial.3&&initial.4==0&&initial.5==0)?;
    let mut sink=HelperSink::new(state.clone(),path.to_path_buf());
    sink.start().map_err(|_|bad())?;
    let started=state.snapshot().map_err(|_|bad())?;
    check(started.0==0&&started.2&&!started.3&&started.4==1)?;
    // Four 4096-byte chunks, each separately acknowledged by the actual helper.
    sink.write(AudioPacket::Samples(vec![0.25;8192]),&mut Converter::new(None)).map_err(|_|bad())?;
    let admitted=state.snapshot().map_err(|_|bad())?;
    check(admitted.0==8192&&admitted.1==8192&&admitted.2&&!admitted.3&&admitted.4==1)?;
    // FLUSH is an explicit lifecycle operation, never a DATA acknowledgement.
    sink.flush().map_err(|_|bad())?;
    let flushed=state.snapshot().map_err(|_|bad())?;
    check(flushed.0==8192&&flushed.1==8192&&flushed.2&&!flushed.3)?;
    sink.stop().map_err(|_|bad())?;
    let stopped=state.snapshot().map_err(|_|bad())?;
    check(stopped.0==8192&&stopped.1==8192&&!stopped.2&&!stopped.3&&stopped.5==1)?;
    // Same epoch models explicit resume: samples remain cumulative and the helper
    // opens a fresh acknowledged stream after the previous STOP completed.
    sink.start().map_err(|_|bad())?;
    let restarted=state.snapshot().map_err(|_|bad())?;
    check(restarted.0==8192&&restarted.2&&!restarted.3&&restarted.4==2)?;
    sink.write(AudioPacket::Samples(vec![0.25;4]),&mut Converter::new(None)).map_err(|_|bad())?;
    let resumed=state.snapshot().map_err(|_|bad())?;
    check(resumed.0==8196&&resumed.1==8196&&resumed.2&&!resumed.3&&resumed.4==2)?;
    sink.stop().map_err(|_|bad())?;
    let final_state=state.snapshot().map_err(|_|bad())?;
    check(final_state.0==8196&&final_state.1==8196&&!final_state.2&&!final_state.3&&final_state.4==2&&final_state.5==2)?;
    drop(check);Ok(checks)
}

#[cfg(any(test, feature = "qualification"))]
#[derive(Default)]
pub struct PacingClockProof {
    pub checks: u32,
    pub packets: u64,
    pub samples: u64,
    pub nonzero: u64,
    pub starts: u64,
    pub stops: u64,
    pub pause_hold_ms: u64,
    pub elapsed_ms: u64,
    pub first_stream_elapsed_ms: u64,
    pub content_ms: u64,
}

/// Generated PCM through the actual helper sink, never Session/authentication/DAC.
/// Only the host-guarded CLI calls this; the host owns and joins the discard helper.
#[cfg(any(test, feature = "qualification"))]
pub fn pacing_clock_fixture_checks(path: &std::path::Path) -> std::io::Result<PacingClockProof> {
    crate::host_only(true).map_err(|_| std::io::Error::from(std::io::ErrorKind::PermissionDenied))?;
    let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut checks = pacing::fixture_checks().map_err(|_| bad())?
        .checked_add(pacing::persistent_fixture_checks().map_err(|_| bad())?).ok_or_else(bad)?
        .checked_add(pacing::clock_fixture_checks().map_err(|_| bad())?).ok_or_else(bad)?;
    let mut check = |valid: bool| -> std::io::Result<()> {
        if !valid { return Err(bad()); }
        checks = checks.checked_add(1).ok_or_else(bad)?;
        Ok(())
    };
    let state = PcmState::new();
    // Explicit fixture-only persistent choice. Production config/new is unchanged.
    state.0.output.lock().map_err(|_| bad())?.pacer = Pacer::persistent();
    state.begin_epoch(1).map_err(|_| bad())?;
    let initial = state.snapshot().map_err(|_| bad())?;
    check(initial == (0, 0, false, false, 0, 0))?;
    let mut sink = HelperSink::new(state.clone(), path.to_path_buf());
    let mut converter = Converter::new(None);
    let began = Instant::now();
    let deadline = began + Duration::from_secs(145);
    let operation = (|| -> std::io::Result<PacingClockProof> {
        sink.start().map_err(|_| bad())?;
        check(state.snapshot().map_err(|_| bad())? == (0, 0, true, false, 1, 0))?;
        let mut packets = 0u64;
        let mut first_stream_elapsed_ms = 0u64;
        for count in [13000u64, 100u64] {
            for _ in 0..count {
                if Instant::now() >= deadline { return Err(std::io::ErrorKind::TimedOut.into()); }
                // One 10ms stereo packet; the ordinary sink owns conversion,
                // pacing, bounded DSCP DATA and exact ACK admission accounting.
                sink.write(AudioPacket::Samples(vec![0.25; 882]), &mut converter).map_err(|_| bad())?;
                packets += 1;
                let value = state.snapshot().map_err(|_| bad())?;
                check(value.0 == packets * 882 && value.1 == value.0 && value.2 && !value.3)?;
            }
            sink.stop().map_err(|_| bad())?;
            let stopped = state.snapshot().map_err(|_| bad())?;
            if packets == 13000 {
                first_stream_elapsed_ms = began.elapsed().as_millis().try_into().map_err(|_| bad())?;
            }
            let (_, helper_started, acknowledged_stops) = state.recovery_status().map_err(|_| bad())?;
            check(stopped.0 == packets * 882 && stopped.1 == stopped.0 && !stopped.2 && !stopped.3
                && !helper_started && acknowledged_stops == (if packets == 13000 { 1 } else { 2 })
                && (packets != 13000 || (130000..145000).contains(&first_stream_elapsed_ms)))?;
            if packets == 13000 {
                std::thread::sleep(Duration::from_millis(200));
                check(state.snapshot().map_err(|_| bad())? == stopped)?;
                sink.start().map_err(|_| bad())?;
                let resumed = state.snapshot().map_err(|_| bad())?;
                check(resumed.0 == stopped.0 && resumed.1 == stopped.1 && resumed.2 && !resumed.3
                    && resumed.4 == 2 && resumed.5 == 1)?;
            }
        }
        let final_state = state.snapshot().map_err(|_| bad())?;
        let elapsed_ms: u64 = began.elapsed().as_millis().try_into().map_err(|_| bad())?;
        check(packets == 13100 && final_state == (11554200, 11554200, false, false, 2, 2)
            && (131199..145000).contains(&elapsed_ms))?;
        Ok(PacingClockProof {checks: 0, packets, samples: final_state.0, nonzero: final_state.1,
            starts: final_state.4, stops: final_state.5, pause_hold_ms: 200, elapsed_ms, first_stream_elapsed_ms,
            content_ms: final_state.0 * 1000 / 88200})
    })();
    // Error never becomes success. Close the owned transport before returning,
    // allowing the separately owned helper process to be reconciled by the host.
    if operation.is_err() { let _ = sink.stop(); }
    drop(sink);
    let mut proof = operation?;
    drop(check);
    proof.checks = checks;
    Ok(proof)
}

/// Generated-only exact DSCP bytes through the actual HelperSink; no Session/Player.
/// Private peer buffers are bounded to one production DATA chunk and never exported.
#[cfg(any(test, feature = "qualification"))]
pub(crate) fn pcm_conversion_sink_checks() -> std::io::Result<(u32,u64,u64)> {
    use std::{fs,io::{Read,Write},os::unix::{fs::{DirBuilderExt,PermissionsExt},net::UnixListener},
        sync::atomic::{AtomicU32,Ordering}};
    static SERIAL:AtomicU32=AtomicU32::new(0);
    let bad=||std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut compared=0u64; let mut admitted=0u64;
    for case in 0..4 {
        let samples:Vec<f64>=match case {
            0=>(0..8194).map(|i|[-2.0,-1.0,-0.5/32768.0,0.0,0.5/32768.0,1.0,2.0,0.25][i%8]).collect(),
            1=>vec![0.0;2050],2=>vec![f64::NAN,0.0],_=>vec![f64::INFINITY,0.0],
        };
        let positive=case<2;
        let expected_samples=if positive {samples.len() as u64}else{0};
        let expected_nonzero=if positive {samples.iter().filter(|v|(**v*32768.0).round() as i16!=0).count() as u64}else{0};
        let expected=samples.clone();
        let directory=std::env::temp_dir().join(format!("disc-pcm-bytes-{}-{}",std::process::id(),SERIAL.fetch_add(1,Ordering::SeqCst)));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let path=directory.join("audio.sock");
        // Capture every fallible setup/write/peer result before independently removing owned paths.
        let case_result=(||->std::io::Result<u64> {
            let listener=UnixListener::bind(&path)?;
            fs::set_permissions(&path,fs::Permissions::from_mode(0o600))?;
            let peer=std::thread::Builder::new().spawn(move ||->std::io::Result<u64> {
                listener.set_nonblocking(true)?;
                let deadline=Instant::now()+Duration::from_secs(2);
                let mut stream=loop {match listener.accept() {
                    Ok((s,_))=>break s,
                    Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{
                        if Instant::now()>=deadline {return Err(std::io::ErrorKind::TimedOut.into());}
                        std::thread::sleep(Duration::from_millis(1));
                    },Err(e)=>return Err(e),
                }};
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                stream.set_write_timeout(Some(Duration::from_secs(2)))?;
                let mut header=[0u8;12]; let mut start=[0u8;8];
                stream.read_exact(&mut header)?; stream.read_exact(&mut start)?;
                if header!=audio_transport::header(audio_transport::START,8)
                    || start!=[0x44,0xac,0,0,2,0,1,0] {return Err(std::io::ErrorKind::InvalidData.into());}
                stream.write_all(&audio_transport::header(audio_transport::START|0x80,0))?;
                let mut bytes=[0u8;audio_transport::PCM_BYTES]; let mut count=0u64;
                if positive {
                    for chunk in expected.chunks(audio_transport::PCM_BYTES/2) {
                        stream.read_exact(&mut header)?;
                        if header!=audio_transport::header(audio_transport::DATA,chunk.len()*2) {return Err(std::io::ErrorKind::InvalidData.into());}
                        stream.read_exact(&mut bytes[..chunk.len()*2])?;
                        for (sample,encoded) in chunk.iter().zip(bytes.chunks_exact(2)) {
                            let old=(*sample*32768.0).round() as i16;
                            if encoded!=old.to_le_bytes() {return Err(std::io::ErrorKind::InvalidData.into());}
                        }
                        count+=chunk.len() as u64*2;
                        stream.write_all(&audio_transport::header(audio_transport::DATA|0x80,0))?;
                    }
                }
                // Invalid packets must produce no DATA; the next observed command is STOP.
                stream.read_exact(&mut header)?;
                if header!=audio_transport::header(audio_transport::STOP,0) {return Err(std::io::ErrorKind::InvalidData.into());}
                stream.write_all(&audio_transport::header(audio_transport::STOP|0x80,0))?;
                Ok(count)
            })?;
            let work=(||->std::io::Result<()> {
                let state=PcmState::new(); state.begin_epoch(1).map_err(|_|bad())?;
                let mut sink=HelperSink::new(state.clone(),path.clone()); sink.start().map_err(|_|bad())?;
                if state.snapshot().map_err(|_|bad())?!=(0,0,true,false,1,0) {return Err(bad());}
                let mut converter=Converter::new(None);
                let result=samples.chunks(pacing::MAX_PACKET_FRAMES as usize*2).try_for_each(|packet|
                    sink.write(AudioPacket::Samples(packet.to_vec()),&mut converter));
                if result.is_ok()!=positive {return Err(bad());}
                let snapshot=state.snapshot().map_err(|_|bad())?;
                if snapshot.0!=expected_samples || snapshot.1!=expected_nonzero || snapshot.3==positive {return Err(bad());}
                sink.stop().map_err(|_|bad())?;
                let stopped=state.snapshot().map_err(|_|bad())?;
                if stopped.2 || stopped.0!=expected_samples || stopped.1!=expected_nonzero || stopped.5!=u64::from(positive) {return Err(bad());}
                if state.recovery_status().map_err(|_|bad())?!=(false,false,1) {return Err(bad());}
                Ok(())
            })();
            let joined=peer.join().map_err(|_|bad());
            work?; joined?
        })();
        let removed_socket=match fs::remove_file(&path) {Ok(())=>Ok(()),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(()),Err(e)=>Err(e)};
        let removed_directory=fs::remove_dir(&directory);
        let bytes=case_result?; removed_socket?; removed_directory?;
        compared=compared.checked_add(bytes).ok_or_else(bad)?;
        admitted=admitted.checked_add(expected_samples).ok_or_else(bad)?;
    }
    Ok((24,compared,admitted))
}

#[cfg(test)]
mod eos_finish_tests {
    use super::*;
    use std::{fs,io::{Read,Write},os::unix::{fs::{DirBuilderExt,PermissionsExt},net::UnixListener},
        sync::atomic::{AtomicU32,Ordering}};

    // The actual HelperSink/Transport exchange against one private synthetic peer.
    // mode0=natural finish,1=ordinary stop,2=control interrupt,3=expired work reserve.
    fn exercise(mode:u32)->std::io::Result<(u64,u64,u64,u64,bool,Duration)> {
        static SERIAL:AtomicU32=AtomicU32::new(0);
        let bad=||std::io::Error::from(std::io::ErrorKind::InvalidData);
        let dir=std::env::temp_dir().join(format!("disc-eos-finish-{}-{}",std::process::id(),SERIAL.fetch_add(1,Ordering::SeqCst)));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let path=dir.join("audio.sock");let listener=UnixListener::bind(&path)?;
        fs::set_permissions(&path,fs::Permissions::from_mode(0o600))?;
        let state=PcmState::new();state.begin_epoch(1).map_err(|_|bad())?;
        let interrupted=state.clone();
        let peer=std::thread::spawn(move ||->std::io::Result<(u64,u64)> {
            listener.set_nonblocking(true)?;let until=Instant::now()+Duration::from_secs(3);
            let mut stream=loop {match listener.accept() {
                Ok((stream,_))=>break stream,
                Err(error) if error.kind()==std::io::ErrorKind::WouldBlock=>{
                    if Instant::now()>=until {return Err(std::io::ErrorKind::TimedOut.into());}
                    std::thread::sleep(Duration::from_millis(1));
                },Err(error)=>return Err(error),
            }};
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            stream.set_write_timeout(Some(Duration::from_secs(3)))?;
            let mut synthetic=0u64;let mut stops=0u64;let mut real=false;let mut started=false;
            loop {
                let mut header=[0u8;12];let n=stream.read(&mut header[..1])?;
                if n==0 {break;}stream.read_exact(&mut header[1..])?;
                let length=u32::from_le_bytes(header[8..12].try_into().map_err(|_|bad())?) as usize;
                if length>4096||header!=audio_transport::header(header[5],length) {return Err(bad());}
                let mut data=[0u8;4096];stream.read_exact(&mut data[..length])?;
                match header[5] {
                    audio_transport::START if !started&&length==8=>started=true,
                    audio_transport::DATA if started&&stops==0&&length==8&&!real=>{
                        if data[..8]!=[255,127,0,128,255,127,0,128] {return Err(bad());}real=true;
                    },
                    audio_transport::DATA if started&&real&&stops==0&&length==1408=>{
                        if data[..length].iter().any(|v|*v!=0) {return Err(bad());}
                        synthetic+=352;
                        if mode==2&&synthetic==3520 {interrupted.interrupt().map_err(|_|bad())?;}
                    },
                    audio_transport::STOP if started&&stops==0&&length==0=>stops=1,
                    _=>return Err(bad()),
                }
                stream.write_all(&audio_transport::header(header[5]|0x80,0))?;
            }
            Ok((synthetic,stops))
        });
        let before=*EOS_SYNTHETIC_FRAMES.lock().map_err(|_|bad())?;
        let result=(||->std::io::Result<(bool,Duration)> {
            let mut sink=HelperSink::new(state.clone(),path.clone());sink.start().map_err(|_|bad())?;
            sink.write(AudioPacket::Samples(vec![1.0,-1.0,1.0,-1.0]),&mut Converter::new(None)).map_err(|_|bad())?;
            let start=Instant::now();
            let result=match mode {
                1=>sink.stop(),
                3=>sink.finish_with_end(Instant::now()+EOS_EXCHANGE_RESERVE),
                _=>sink.finish(),
            };
            Ok((result.is_ok(),start.elapsed()))
        })();
        let joined=peer.join().map_err(|_|bad());
        let removed=fs::remove_file(&path).and_then(|_|fs::remove_dir(&dir));
        let (ok,elapsed)=result?;let (sent,stops)=joined??;removed?;
        let output=state.snapshot().map_err(|_|bad())?;
        let counted=EOS_SYNTHETIC_FRAMES.lock().map_err(|_|bad())?.checked_sub(before).ok_or_else(bad)?;
        if counted!=sent || output.0!=4 || output.1!=4 || output.2 || output.3!=(mode==3) {return Err(bad());}
        if mode==3 && state.failure_reason()!=Some("sink") {return Err(bad());}
        Ok((sent,stops,output.0,output.1,ok,elapsed))
    }

    #[test]
    fn eos_finish_uses_real_sink_separate_counts_cancel_and_deadline() {
        let eos=exercise(0).expect("private EOS fixture");
        assert_eq!((eos.0,eos.1,eos.2,eos.3,eos.4),(17600,1,4,4,true));
        assert!(eos.5>=Duration::from_millis(559)&&eos.5<EOS_FINISH_CAP);
        let stop=exercise(1).expect("private ordinary STOP fixture");
        assert_eq!((stop.0,stop.1,stop.4),(0,1,true));
        let cancel=exercise(2).expect("private interrupted EOS fixture");
        assert_eq!((cancel.0,cancel.1,cancel.4),(3520,1,true));
        assert!(cancel.5<EOS_EXCHANGE_RESERVE);
        let expired=exercise(3).expect("private expired EOS fixture");
        assert_eq!((expired.0,expired.1,expired.4),(0,0,false));
        assert!(expired.5<EOS_EXCHANGE_RESERVE);
    }

    #[test]
    fn eos_finish_dispatch_keeps_default_and_command_stops() {
        assert_eq!(librespot_playback::player::eos_finish_dispatch_fixture_checks().ok(),Some(3));
    }
}

#[cfg(test)]
mod playback_diagnostic_tests {
    #[test]
    fn helper_start_diagnostic_preserves_category_without_private_text() {
        use super::{HelperStartFailure as Stage, helper_start_failure_line};
        let error = std::io::Error::new(std::io::ErrorKind::InvalidData, "private_track_cookie_\"\\\n");
        for stage in [Stage::Unavailable, Stage::Transport, Stage::OutputLock, Stage::Paced] {
            let line = helper_start_failure_line(stage, Some(&error));
            assert!(line.len() <= 256 && line.ends_with('\n') && !line.contains("private_track_cookie"));
            assert!(line.contains("\"io_kind\":\"invalid_data\"") && line.contains("\"io_errno\":null"));
        }
        let error = std::io::Error::from_raw_os_error(13);
        assert!(helper_start_failure_line(Stage::Transport, Some(&error)).contains("\"io_errno\":13"));
        assert!(helper_start_failure_line(Stage::Unavailable, None).contains("\"io_kind\":\"none\""));
    }
}

#[cfg(test)]
mod failure_wake_tests {
    use super::*;
    #[tokio::test]
    async fn terminal_sink_changes_wake_without_player_events() {
        let pcm=PcmState::new();
        let mut changed=pcm.subscribe();
        let sink=PacedSink::new(pcm.clone());
        sink.fail_packet();
        tokio::time::timeout(Duration::from_millis(100),changed.changed()).await.unwrap().unwrap();
        assert!(pcm.snapshot().unwrap().3);
        let pcm=PcmState::new();let mut changed=pcm.subscribe();
        {let mut output=pcm.0.output.lock().unwrap();fail_locked(&mut output,&pcm.0);}
        tokio::time::timeout(Duration::from_millis(100),changed.changed()).await.unwrap().unwrap();
        assert!(pcm.snapshot().unwrap().3);
        let pcm=PcmState::new();let mut changed=pcm.subscribe();pcm.closing().unwrap();
        tokio::time::timeout(Duration::from_millis(100),changed.changed()).await.unwrap().unwrap();
        assert!(pcm.recovery_status().unwrap().0);
    }
}

#[cfg(test)]
mod resilience_tests {
    use super::*;
    #[tokio::test(flavor="current_thread")]
    async fn dropping_timed_out_close_keeps_runtime_responsive() {
        let gate=Arc::new((Mutex::new(false),Condvar::new()));
        let owner=ClosingOwner::held_fixture(gate.clone());
        // A separate release bounds a regression; a blocking Drop still fails
        // the elapsed assertion instead of hanging the test process forever.
        let release=std::thread::spawn(move||{
            std::thread::sleep(Duration::from_millis(200));
            let(lock,wake)=&*gate;*lock.lock().unwrap()=true;wake.notify_all();
        });
        let start=Instant::now();drop(owner);
        assert!(start.elapsed()<Duration::from_millis(100));
        tokio::time::timeout(Duration::from_millis(50),tokio::task::yield_now()).await.unwrap();
        release.join().unwrap();
    }
    #[test]
    fn failure_cannot_be_cleared_by_late_seek_ack() {
        let pcm=PcmState::new();pcm.begin_epoch(1).unwrap();
        let mut sink=PacedSink::new(pcm.clone());sink.start().unwrap();
        pcm.interrupt().unwrap();sink.fail_packet();
        assert!(pcm.seek_flushed().is_err());
        assert!(pcm.0.output.lock().unwrap().interruption.is_some());
        assert!(sink.write(AudioPacket::Samples(vec![0.0;4]),&mut Converter::new(None)).is_err());
        assert!(sink.start().is_err());assert_eq!(pcm.snapshot().unwrap().0,0);
    }
    #[test]
    fn failure_during_paced_wait_returns_error_to_stop_decoder() {
        let pcm=PcmState::new();pcm.begin_epoch(1).unwrap();
        let mut sink=PacedSink::new(pcm.clone());sink.start().unwrap();
        let decoder=std::thread::spawn(move|| {
            let mut converter=Converter::new(None);
            for _ in 0..1000 {
                if sink.write(AudioPacket::Samples(vec![0.0;8192]),&mut converter).is_err(){return true;}
            }
            false
        });
        let deadline=Instant::now()+Duration::from_secs(2);
        while !pcm.waiting_fixture().unwrap(){assert!(Instant::now()<deadline);std::thread::sleep(Duration::from_millis(1));}
        PacedSink::new(pcm.clone()).fail_packet();
        assert!(decoder.join().unwrap());
        let snapshot=pcm.snapshot().unwrap();assert!(snapshot.3);assert!(snapshot.0<8192*1000);
    }
}

#[cfg(test)]
mod reaper_limit_tests {
    use super::*;
    #[tokio::test(flavor="current_thread")]
    async fn outstanding_joins_bound_players_and_report_failed_playback() {
        // Isolate the process-global capacity from the other Player fixtures.
        if std::env::var_os("DISC_REAPER_LIMIT_CHILD").is_none() {
            let result=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","native_player::reaper_limit_tests::outstanding_joins_bound_players_and_report_failed_playback"])
                .env("DISC_REAPER_LIMIT_CHILD","1").output().unwrap();
            assert!(result.status.success(),"{}{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));return;
        }
        let release=Arc::new((Mutex::new(false),Condvar::new()));
        for _ in 0..MAX_PLAYER_OWNERS {drop(ClosingOwner::held_fixture(release.clone()));}
        let session=Session::new(Default::default(),None);
        let mut refused=crate::resident_player::ResidentPlayer::new_after(session.clone(),7).ok().unwrap();
        assert!(refused.handle().snapshot().ok().unwrap().failed);
        assert_eq!(*PLAYER_OWNERS.lock().unwrap(),MAX_PLAYER_OWNERS);
        *release.0.lock().unwrap()=true;release.1.notify_all();
        let deadline=tokio::time::Instant::now()+Duration::from_secs(5);
        while *PLAYER_OWNERS.lock().unwrap()!=0 {assert!(tokio::time::Instant::now()<deadline);tokio::time::sleep(Duration::from_millis(5)).await;}
        // The actor retains failure, retires it on a later Select, then retries
        // construction. Exercise that exact retained-owner sequence.
        refused.retire_playback().await.ok().unwrap();
        assert!(refused.handle().snapshot().ok().unwrap().join_complete);drop(refused);
        let mut fresh=crate::resident_player::ResidentPlayer::new_after(session.clone(),7).ok().unwrap();
        assert!(!fresh.handle().snapshot().ok().unwrap().failed);
        fresh.close().await.ok().unwrap();
        assert_eq!(*PLAYER_OWNERS.lock().unwrap(),0);session.shutdown();
    }
}

#[cfg(test)]
mod thread_limit_tests {
    use super::*;
    use crate::resident_player::ResidentPlayer;

    mod pressure { include!("../../third_party/fixtures/thread_limit.rs"); }
    use pressure::Occupied;

    #[tokio::test(flavor = "current_thread")]
    async fn player_start_load_retire_and_retry_under_thread_pressure() {
        if std::env::var_os("DISC_TEST_THREAD_LIMIT").is_none() { return; }
        let session = Session::new(Default::default(), None);
        let mut occupied = Occupied::fill();
        let mut refused = ResidentPlayer::new_after(session.clone(), 7).ok().unwrap();
        assert!(refused.handle().snapshot().ok().unwrap().failed);
        assert!(refused.retire_playback().await.is_ok());
        assert!(!session.is_invalid());

        // The kernel may release a PID just after join returns. A new
        // selection must succeed once that single decoder slot is available.
        occupied.free_one();
        let mut player = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let mut player = ResidentPlayer::new_after(session.clone(), 7).ok().unwrap();
                if !player.handle().snapshot().ok().unwrap().failed { break player; }
                assert!(player.retire_playback().await.is_ok());
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        let mut cancel: crate::Cancellation = Box::pin(std::future::pending());
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            player.select_fixture_no_preflight("spotify:track:0000000000000000000001", &mut cancel),
        ).await.unwrap();
        assert!(result.is_err());
        let view = player.handle().snapshot().ok().unwrap();
        assert!(view.failed && !view.sink_running && view.pcm_samples == 0);
        assert_eq!(view.failure, Some("unknown"));
        assert!(player.retire_playback().await.is_ok());
        assert!(player.handle().snapshot().ok().unwrap().join_complete);
        assert!(!session.is_invalid());

        drop(occupied);
        let mut retry = ResidentPlayer::new_after(session.clone(), view.generation).ok().unwrap();
        let (_, written) = retry.fixture_start_pcm().ok().unwrap();
        tokio::time::timeout(Duration::from_secs(3), written).await.unwrap().unwrap();
        assert!(retry.handle().snapshot().ok().unwrap().pcm_samples > 0);
        assert!(retry.close().await.is_ok());
        assert!(session.is_invalid());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn full_thread_table_keeps_dropped_join_and_session_until_exit() {
        if std::env::var_os("DISC_TEST_THREAD_LIMIT").is_none() { return; }
        let session = Session::new(Default::default(), None);
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let mut held = ClosingOwner::held_fixture(release.clone());
        held.session = Some(session.clone());
        let _occupied = Occupied::fill();
        drop(held);
        let retained = *PLAYER_OWNERS.lock().unwrap();
        let early_shutdown = session.is_invalid();
        *release.0.lock().unwrap() = true;
        release.1.notify_all();
        assert_eq!(retained, 1);
        assert!(!early_shutdown);
        tokio::time::timeout(Duration::from_secs(3), async {
            while *PLAYER_OWNERS.lock().unwrap() != 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        assert!(session.is_invalid());
    }
}
