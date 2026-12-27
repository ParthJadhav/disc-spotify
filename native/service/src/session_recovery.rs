//! Private native epoch handoff. No credentials are serialized by this module.
use crate::diagnostics::{self, RecoveryReason};
use super::{Authenticated, Failure, Payload, Result, Shared, State, Vault, WorkKind, config};
#[cfg(any(test, feature = "qualification"))]
use super::{fixture_payload, memory_session};
use std::{sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, Ordering}}, time::Duration};
use tokio::sync::{Notify, watch};

pub(super) struct Held {
    pub vault: Vault,
    pub payload: Payload,
    pub premium_required: bool,
}
#[derive(Default)]
struct Intent {
    positive_invalid: bool,
    network_down_since: Option<tokio::time::Instant>,
    logout: bool,
    stop: bool,
    retry: bool,
    // This epoch's backoff ended early (network, clock or recovery_retry): the next delay restarts at 1 s.
    expedited: bool,
    authenticated: Option<tokio::time::Instant>,
    invalidated_at: Option<tokio::time::Instant>,
    retry_after: Duration,
    held: Option<Held>,
}
#[cfg(any(test, feature = "qualification"))]
#[derive(Default)]
pub(super) struct Fixture {
    #[cfg(test)]
    pub epoch_states:Vec<Shared>,
    #[cfg(test)]
    pub missing_page_result:bool,
    #[cfg(test)]
    pub premium_on_pairing:bool,
    #[cfg(test)]
    pub restore_calls:u32,
    #[cfg(test)]
    pub restore_faults:std::collections::VecDeque<&'static str>,
    #[cfg(test)]
    pub restore_gate:Option<tokio::sync::oneshot::Receiver<()>>,
    #[cfg(test)]
    pub preflight_gate:Option<tokio::sync::oneshot::Receiver<()>>,
    #[cfg(test)]
    pub preflight_checks:u32,
    #[cfg(test)]
    pub publication_checks:u32,
    #[cfg(test)]
    pub publication_gate:Option<tokio::sync::oneshot::Receiver<()>>,
    #[cfg(test)]
    pub control_gate:Option<tokio::sync::oneshot::Receiver<()>>,
    #[cfg(test)]
    pub real_restore:bool,
    #[cfg(test)]
    // Synthetic resident_playback/kind-4 confirmation timeout, after real Play.
    pub control_timeout:bool,
    #[cfg(test)]
    // Synthetic backoff wake inputs: default route present (None = present) and a wall-clock step.
    pub network:Option<bool>,
    #[cfg(test)]
    // Or the real decision over a synthetic /proc/net/route and wlan0 operstate.
    pub route_table:Option<String>,
    #[cfg(test)]
    pub operstate:Option<String>,
    #[cfg(test)]
    pub clock_step_ms:i64,
    #[cfg(test)]
    pub clock_untrusted:bool,
    #[cfg(test)]
    // Old timing fixtures use exactly one second. Fleet tests inject a seeded phase.
    pub first_probe: Option<Duration>,
    #[cfg(test)]
    pub paused_track: Option<librespot_playback::player::FixtureSeekSource>,
    pub skip_player: bool,
    pub auto_players_constructed: u32,
    pub paging: bool,
    pub paging_delay: Duration,
    pub paging_selected: Option<(String,u8)>,
    pub paging_poll_gate: Option<tokio::sync::oneshot::Receiver<()>>,
    pub paging_gate_waiting: bool,
    pub paging_jobs_polled: u32,
    pub attempts: u32,
    pub transient_failures: u32,
    pub refuse: bool,
    #[cfg(test)]
    pub close_timeout:bool,
    #[cfg(test)]
    pub logout_close_timeout:bool,
    #[cfg(test)]
    pub erase_failure:bool,
    #[cfg(test)]
    pub accept_errors:std::collections::VecDeque<i32>,
    pub sessions: u32,
    pub joins: u32,
    pub joined_samples: Option<u64>,
    pub active: Option<librespot_core::Session>,
    pub backoffs: u32,
    #[cfg(test)]
    pub backoff_delays:Vec<Duration>,
    pub helper_path: Option<std::path::PathBuf>,
    pub start_pcm: bool,
    pub pcm_packet: Option<(crate::native_player::PcmState, tokio::sync::oneshot::Receiver<()>)>,
    pub latch_invalid_failure: bool,
    pub uncertain_commit: bool,
    pub invalidate_on_logout: bool,
    pub accept_error: bool,
    pub fs_started: bool,
    pub fs_finished: bool,
    pub signal_erase: bool,
    pub erase_started: bool,
    pub erase_finished: bool,
    pub signal_on_logout: bool,
    pub hold_shutdown: bool,
    pub shutdown_fenced: bool,
    pub shutdown_vault: Option<(u64,u64,i64,i64,u64)>,
}
// Allow an AP restart without restarting abandoned playback indefinitely.
pub(super) const AUTO_PLAY_LIMIT: Duration = Duration::from_secs(2 * 60);
pub(super) const RESUME_LIMIT: Duration = Duration::from_secs(10 * 60);
pub(super) struct Resume {
    pub queue: super::queue_actor::QueueState,
    pub view: super::PlaybackView,
    pub attempts: u8,
    pub deadline: tokio::time::Instant,
    pub play_sent: bool,
    pub auto_play_until: tokio::time::Instant,
}
impl Resume {
    pub fn ready_phase(&mut self)->&'static str {
        if !self.play_sent && tokio::time::Instant::now()>self.auto_play_until {
            self.view.phase="paused";
        }
        self.view.phase
    }
}
#[derive(Default)]
pub(super) struct ResumeState {pub saved:Option<Resume>,pub canceled:bool,pub failed:Option<super::PlaybackView>}
pub(super) struct Context {
    pub resume: Arc<Mutex<ResumeState>>,
    pub diagnostics: Arc<Mutex<(RecoveryReason,u32)>>,
    intent: Mutex<Intent>,
    pub global_stop: watch::Receiver<bool>,
    pub local_stop: watch::Sender<bool>,
    wake: watch::Sender<u64>,
    pub delay: Duration,
    pub min_delay: Duration,
    #[cfg(any(test, feature = "qualification"))]
    pub fixture: Option<Arc<Mutex<Fixture>>>,
    pub continuation: bool,
    expedite: Notify,
    backoff_until: Mutex<Option<tokio::time::Instant>>,
    // Carried across epochs (inherit): a route or clock change during an attempt wakes the next backoff.
    offline: AtomicBool,
    // no 64-bit atomics on MIPS32: a Mutex, read only while a backoff sleeps
    skew: Mutex<i64>,
}
// Optional STATUS state.recovery while signing in from the saved grant (INFO recovery_retry:1).
// retry_in_ms is the remaining backoff; 0 while an attempt runs.
#[derive(Clone,Copy,Debug,PartialEq,serde::Serialize)]
pub(super) struct Hint {
    pub waiting_for_network:bool,pub retry_in_ms:u64,
    #[serde(skip_serializing_if="Option::is_none")]
    pub reason:Option<RecoveryReason>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub attempts:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub retry_after_ms:Option<u64>,
}
// NTP stepping the clock after a boot without RTC makes TLS validation start to succeed.
const CLOCK_STEP_MS: i64 = 30_000;
impl Context {
    pub fn new(held: Option<Held>, delay: Duration,
        #[cfg(any(test, feature = "qualification"))] fixture: Option<Arc<Mutex<Fixture>>>,
        global_stop: watch::Receiver<bool>, local_stop: watch::Sender<bool>) -> Self {
        let continuation = held.is_some();
        let (wake, _) = watch::channel(0);
        Self { diagnostics:Arc::new(Mutex::new((RecoveryReason::Unknown,0))), resume:Arc::new(Mutex::new(ResumeState::default())), intent: Mutex::new(Intent { held, ..Default::default() }), global_stop, local_stop, wake, delay, min_delay:Duration::ZERO,
            #[cfg(any(test, feature = "qualification"))] fixture,
            continuation,
            expedite:Notify::new(), backoff_until:Mutex::new(None), offline:AtomicBool::new(false), skew:Mutex::new(0) }
            .sampled()
    }
    fn sampled(self)->Self {*self.skew_lock()=self.skew_ms();self}
    pub fn observed(&self)->(bool,i64) {(self.offline.load(Ordering::Relaxed),*self.skew_lock())}
    pub fn inherit(&self,(offline,skew):(bool,i64)) {self.offline.store(offline,Ordering::Relaxed);*self.skew_lock()=skew;}
    fn skew_lock(&self)->std::sync::MutexGuard<'_,i64> {self.skew.lock().unwrap_or_else(|e|e.into_inner())}
    pub fn invalidating(&self) -> bool { self.intent.lock().unwrap_or_else(|e|e.into_inner()).positive_invalid }
    pub fn logout(&self) -> bool { self.intent.lock().unwrap_or_else(|e|e.into_inner()).logout }
    pub fn request_logout(&self) -> bool {
        let mut i=self.intent.lock().unwrap_or_else(|e|e.into_inner());
        let fresh=!i.logout; i.logout=true; drop(i);self.request_stop();fresh
    }
    pub fn request_stop(&self) {
        self.intent.lock().unwrap_or_else(|e|e.into_inner()).stop=true;
        let mut resume=self.resume.lock().unwrap_or_else(|e|e.into_inner());resume.saved=None;resume.canceled=true;resume.failed=None;
        drop(resume);
        self.wake.send_modify(|v|*v=v.saturating_add(1));
    }
    pub fn fail_resume(&self,state:&mut State) {
        self.request_stop();state.playback_failed();state.reconnecting=false;
        self.resume.lock().unwrap_or_else(|e|e.into_inner()).failed=Some(state.playback);
    }
    pub fn playback_started(&self) {
        let mut resume=self.resume.lock().unwrap_or_else(|e|e.into_inner());resume.canceled=false;resume.failed=None;
    }
    pub fn is_fixture(&self) -> bool {
        #[cfg(any(test, feature = "qualification"))]
        { self.fixture.is_some() }
        #[cfg(not(any(test, feature = "qualification")))]
        { false }
    }
    pub fn resume_pending(&self)->bool {self.resume.lock().unwrap_or_else(|e|e.into_inner()).saved.is_some()}
    pub fn resume_attempt(&self)->bool {
        let mut resume=self.resume.lock().unwrap_or_else(|e|e.into_inner());
        if let Some(saved)=&mut resume.saved {saved.play_sent=false;if saved.attempts>=3 {return false;}saved.attempts+=1;}
        resume.saved.is_some()
    }
    pub fn expire_resume(&self,state:&mut State) {
        let mut resume=self.resume.lock().unwrap_or_else(|e|e.into_inner());
        if resume.saved.as_ref().is_some_and(|s|!s.play_sent && tokio::time::Instant::now()>=s.deadline) {
            // Check and take under one lock: a concurrent Stop/Logout cannot
            // clear the intent and then have expiry publish a spurious failure.
            resume.saved.take();resume.canceled=true;
            state.playback_failed();state.reconnecting=false;resume.failed=Some(state.playback);
            drop(resume);
            self.wake.send_modify(|v|*v=v.saturating_add(1));
        }
    }
    pub fn authenticated(&self)->bool {
        let i=self.intent.lock().unwrap_or_else(|e|e.into_inner());
        i.authenticated.is_some_and(|at|i.invalidated_at.unwrap_or_else(tokio::time::Instant::now).saturating_duration_since(at)>=Duration::from_secs(60))
    }
    pub fn mark_authenticated(&self) {
        let reason=if self.resume_pending(){RecoveryReason::SessionLost}else{RecoveryReason::Unknown};
        *self.diagnostics.lock().unwrap_or_else(|e|e.into_inner())=(reason,0);
        self.intent.lock().unwrap_or_else(|e|e.into_inner()).authenticated=Some(tokio::time::Instant::now());
    }
    pub fn restore_failed(&self) {
        if let Some(saved)=&mut self.resume.lock().unwrap_or_else(|e|e.into_inner()).saved {saved.play_sent=false;}
    }
    pub fn refund_resume_attempt(&self) {
        if let Some(saved)=&mut self.resume.lock().unwrap_or_else(|e|e.into_inner()).saved {
            saved.attempts=saved.attempts.saturating_sub(1);saved.play_sent=false;
        }
    }
    pub fn restore_admitted(&self,state:&mut State,stopping:bool)->bool {
        self.expire_resume(state);
        !state.mutations_closed && state.grant_present && state.work==WorkKind::Recovery
            && self.resume_pending() && !self.logout() && !stopping
    }
    pub async fn fixture_restore_boundary(&self, _publication:bool) {
        #[cfg(test)]
        if let Some(f)=&self.fixture {
            let gate={let mut f=f.lock().unwrap();
                if _publication {f.publication_checks+=1;f.publication_gate.take()}
                else {f.preflight_checks+=1;f.preflight_gate.take()}};
            if let Some(gate)=gate {let _=gate.await;}
        }
    }
    pub async fn fixture_control(&self)->Result<bool> {
        #[cfg(test)]
        if let Some(f)=&self.fixture {
            let gate=f.lock().unwrap().control_gate.take();
            if let Some(gate)=gate {let _=gate.await;}
            let mut fixture=f.lock().unwrap();
            if std::mem::take(&mut fixture.control_timeout) {return Err(Failure::new("resident_playback",4));}
            return Ok(!fixture.real_restore);
        }
        Ok(false)
    }
    pub fn set_resume_paused(&self,paused:bool)->std::result::Result<bool,&'static str> {
        let mut resume=self.resume.lock().unwrap_or_else(|e|e.into_inner());
        let saved=resume.saved.as_mut().ok_or("playback_state")?;
        let phase=if paused {"paused"}else{"playing"};
        let changed=saved.view.phase!=phase;saved.view.phase=phase;
        if !paused {saved.auto_play_until=tokio::time::Instant::now()+AUTO_PLAY_LIMIT;}
        Ok(changed)
    }
    pub fn resume_exhausted(&self)->bool {
        self.resume.lock().unwrap_or_else(|e|e.into_inner()).saved.as_ref().is_some_and(|s|s.attempts>=3)
    }
    // Unit tests replace only the network/load boundary; epoch supervision,
    // credential ownership, command admission and queue publication stay real.
    pub async fn fixture_restore(&self, _state:&Shared)->Result<Option<super::PlaybackView>> {
        #[cfg(test)]
        if let Some(f)=&self.fixture {
            let (fault,gate)={let mut f=f.lock().unwrap();f.restore_calls+=1;(f.restore_faults.pop_front(),f.restore_gate.take())};
            if let Some(gate)=gate {let _=gate.await;}
            if fault==Some("invalid") {
                _state.lock().unwrap().active_session.as_ref().unwrap().shutdown();
                self.observe_invalid(_state);
                return Err(Failure::new("session_recovery",1));
            }
            if let Some(phase)=fault {
                if let Some(phase)=phase.strip_suffix("_aborted") {return Err(Failure::new(phase,10));}
                return Err(Failure::new(phase,if phase=="metadata" {3}else{14}));
            }
            if f.lock().unwrap().real_restore {return Ok(None);}
            let resume=self.resume.lock().unwrap();
            let saved=resume.saved.as_ref().ok_or_else(||Failure::new("session_recovery",1))?;
            return Ok(Some(super::PlaybackView{phase:"paused",generation:saved.view.generation+1,..saved.view}));
        }
        Ok(None)
    }
    #[cfg(any(test, feature = "qualification"))]
    pub fn fixture_logout_cutover(&self) {
        if let Some(fixture)=&self.fixture {
            let fixture=fixture.lock().unwrap_or_else(|e|e.into_inner());
            if fixture.invalidate_on_logout {
                if let Some(session)=&fixture.active {session.shutdown();}
            }
            if fixture.signal_on_logout {unsafe{libc::kill(libc::getpid(),libc::SIGTERM);}}
        }
    }
    #[cfg(any(test, feature = "qualification"))]
    pub fn fixture_shutdown_fenced(&self) {
        if let Some(f)=&self.fixture {f.lock().unwrap_or_else(|e|e.into_inner()).shutdown_fenced=true;}
    }
    #[cfg(any(test, feature = "qualification"))]
    pub async fn fixture_shutdown_hold(&self) {
        if self.fixture.as_ref().is_some_and(|f|{let f=f.lock().unwrap_or_else(|e|e.into_inner());f.hold_shutdown&&f.shutdown_fenced}) {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
    #[cfg(any(test, feature = "qualification"))]
    pub fn fixture_fs(&self, started: bool) {
        if let Some(f)=&self.fixture {
            let mut f=f.lock().unwrap_or_else(|e|e.into_inner());
            if started {f.fs_started=true;}else{f.fs_finished=true;}
            drop(f);self.wake.send_modify(|v|*v=v.saturating_add(1));
        }
    }
    #[cfg(any(test, feature = "qualification"))]
    pub async fn fixture_accept_error(&self)->std::io::Error {
        let mut wake=self.wake.subscribe();
        loop {
            #[cfg(test)]
            if let Some(errno)=self.fixture.as_ref().and_then(|f|f.lock().unwrap().accept_errors.pop_front()) {return std::io::Error::from_raw_os_error(errno);}
            if self.fixture.as_ref().is_some_and(|f|{let f=f.lock().unwrap_or_else(|e|e.into_inner());f.accept_error&&f.fs_started&&!f.fs_finished}) {return std::io::ErrorKind::Other.into();}
            if wake.changed().await.is_err(){std::future::pending::<()>().await;}
        }
    }
    pub fn take_held(&self) -> Option<Held> { self.intent.lock().unwrap_or_else(|e|e.into_inner()).held.take() }
    pub fn handoff(&self, held: Held) { self.intent.lock().unwrap_or_else(|e|e.into_inner()).held=Some(held); }
    pub fn retry(&self) -> bool { self.intent.lock().unwrap_or_else(|e|e.into_inner()).retry }
    pub fn mark_retry(&self) { self.intent.lock().unwrap_or_else(|e|e.into_inner()).retry=true; }
    pub fn record_failure(&self,error:&Failure) {
        self.diagnostics.lock().unwrap_or_else(|e|e.into_inner()).0=error.recovery_reason;
        self.retry_after(error.retry_after);
    }
    pub fn failed_attempt(&self,error:&Failure) {
        self.record_failure(error);
        let mut d=self.diagnostics.lock().unwrap_or_else(|e|e.into_inner());
        d.1=d.1.saturating_add(1);
    }
    pub fn reason(&self)->RecoveryReason {
        if !self.network_up(){return RecoveryReason::NoNetwork;}
        if self.clock_untrusted(){return RecoveryReason::Clock;}
        self.diagnostics.lock().unwrap_or_else(|e|e.into_inner()).0
    }
    pub fn detailed_hint(&self)->Hint {
        let mut hint=self.hint();let reason=self.reason();hint.reason=Some(reason);
        hint.attempts=Some(self.diagnostics.lock().unwrap_or_else(|e|e.into_inner()).1);
        if reason==RecoveryReason::RateLimited {hint.retry_after_ms=Some(self.min_delay.max(self.retry_floor()).as_millis() as u64);}
        hint
    }
    pub fn retry_after(&self,delay:Duration) {self.intent.lock().unwrap_or_else(|e|e.into_inner()).retry_after=delay.min(Duration::from_secs(30));}
    pub fn retry_floor(&self)->Duration {self.intent.lock().unwrap_or_else(|e|e.into_inner()).retry_after}
    pub fn reset_after_logout(&self) {
        *self.intent.lock().unwrap_or_else(|e|e.into_inner())=Intent::default();
        *self.diagnostics.lock().unwrap_or_else(|e|e.into_inner())=(RecoveryReason::Unknown,0);
        if !*self.global_stop.borrow() { self.local_stop.send_replace(false); }
    }
    pub fn explicit_authorize(&self) { self.request_stop();self.intent.lock().unwrap_or_else(|e|e.into_inner()).logout=false; }
    /// Called by the existing epoch monitor: no extra timer, and no network
    /// sampling without an authenticated session. Require three seconds down
    /// to avoid replacing a healthy AP for a single reassociation sample.
    pub fn observe_network(&self, state: &Shared) {
        let s=state.lock().unwrap_or_else(|e|e.into_inner());
        if s.mutations_closed || self.invalidating() || s.active_session.is_none() {
            self.intent.lock().unwrap_or_else(|e|e.into_inner()).network_down_since=None;
            return;
        }
        let up=self.network_up();
        let now=tokio::time::Instant::now();
        let mut intent=self.intent.lock().unwrap_or_else(|e|e.into_inner());
        if up {intent.network_down_since=None;return;}
        let since=*intent.network_down_since.get_or_insert(now);
        if now.duration_since(since)>=Duration::from_secs(3) {
            if let Some(session)=&s.active_session {session.shutdown();}
        }
    }
    pub fn observe_invalid(&self, state: &Shared) -> bool {
        let mut s=state.lock().unwrap_or_else(|e|e.into_inner());
        if s.mutations_closed {return false;}
        if self.invalidating() {return true;}
        if !s.active_session.as_ref().is_some_and(|session|session.is_invalid()) {return false;}
        // The same lock fences accepted commands. Intentional cleanup takes the
        // active marker under this lock before it shuts down/drops a Session.
        {let mut i=self.intent.lock().unwrap_or_else(|e|e.into_inner());i.positive_invalid=true;i.invalidated_at=Some(tokio::time::Instant::now());}
        {
            let mut resume=self.resume.lock().unwrap_or_else(|e|e.into_inner());
            if resume.saved.is_none() && !resume.canceled {
                let view=s.playback_handle.as_ref().and_then(|h|h.snapshot().ok()).unwrap_or(s.playback);
                if view.failed {s.first_failed.get_or_insert_with(tokio::time::Instant::now);}
                let now=tokio::time::Instant::now();
                // A track that ended inside the outage continues with the queue's next track from 0; its
                // two-minute Play window and ten-minute bound run from the track end, not the detection.
                // An accepted Select that has not started its track cannot be continued in another session, and
                // nothing older may replace it: it surfaces as failed playback.
                let candidate=if s.queue.selected() {Some(Err(super::PlaybackView{phase:"failed",failed:true,generation:view.generation,..Default::default()}))}
                    else if super::queue_actor::resumable(&s,view).is_some() {Some(Ok((view,s.queue.clone(),now)))}
                    else if let Some(boundary)=super::queue_actor::boundary_resume(&s,view) {Some(boundary)}
                    else if view.failed {s.last_active.as_ref().filter(|(v,_)|v.generation==view.generation && !s.control_queued && !s.load_queued && s.work!=WorkKind::Select
                        && s.first_failed.is_some_and(|first|first.elapsed()<=Duration::from_secs(5))).cloned().map(|(v,q)|Ok((v,q,now)))}
                    else {None};
                match candidate {
                    Some(Ok((view,queue,at)))=>resume.saved=Some(Resume{queue,view,attempts:0,play_sent:false,deadline:at+RESUME_LIMIT,auto_play_until:at+AUTO_PLAY_LIMIT}),
                    // It cannot continue offline: the next epoch shows failed playback, never a silent idle.
                    Some(Err(failed))=>{resume.canceled=true;resume.failed=Some(failed);},
                    None=>{},
                }
            }
        }
        self.diagnostics.lock().unwrap_or_else(|e|e.into_inner()).0=RecoveryReason::SessionLost;
        s.active_session=None;recovering(&mut s);self.local_stop.send_replace(true);true
    }
    // Stop cancels this track, but must not cancel account authentication.
    // Subscribe before checking the saved intent so a concurrent Stop cannot be missed.
    pub async fn restore_interrupted(&self) {
        let mut wake = self.wake.subscribe();
        let mut global = self.global_stop.clone();
        let mut local = self.local_stop.subscribe();
        loop {
            if !self.resume_pending() || self.logout() { return; }
            tokio::select! {
                _ = global.wait_for(|stop| *stop) => return,
                _ = local.wait_for(|stop| *stop) => return,
                _ = wake.changed() => {},
            }
        }
    }
    pub async fn during_restore<T>(&self, work: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        tokio::select! { biased;
            _ = self.restore_interrupted() => Err(Failure::new("session_recovery", 1)),
            result = work => result,
        }
    }
    pub async fn interrupted(&self) {
        let mut global=self.global_stop.clone(); let mut wake=self.wake.subscribe();
        loop {
            if *global.borrow() || self.logout() { return; }
            tokio::select! { result=global.changed()=>if result.is_err(){return;}, result=wake.changed()=>if result.is_err(){return;} }
        }
    }
    pub async fn backoff(&self) -> Result<()> {
        #[cfg(any(test, feature = "qualification"))]
        if let Some(f)=&self.fixture {
            let mut f=f.lock().unwrap_or_else(|e|e.into_inner());f.backoffs+=1;
            #[cfg(test)]
            f.backoff_delays.push(self.delay);
        }
        let start=tokio::time::Instant::now();
        *self.backoff_until.lock().unwrap_or_else(|e|e.into_inner())=Some(start+self.delay);
        let result=tokio::select! { biased;
            _=self.interrupted()=>Err(Failure::new("session_recovery",1)),
            _=tokio::time::sleep(self.delay)=>Ok(()),
            _=async {
                let earliest = start + self.min_delay;
                self.woken(earliest).await;
                // A manual retry can skip the jitter, never the provider floor.
                *self.backoff_until.lock().unwrap_or_else(|e|e.into_inner()) = Some(earliest);
                tokio::time::sleep_until(earliest).await;
            }=>{self.intent.lock().unwrap_or_else(|e|e.into_inner()).expedited=true;Ok(())},
        };
        *self.backoff_until.lock().unwrap_or_else(|e|e.into_inner())=None;
        result
    }
    // Sample immediately, then offset the first recheck to avoid aligning
    // every device after a shared reboot. Keep the steady one-second cadence.
    fn probe_delay(&self, first: &mut bool) -> Duration {
        if !std::mem::take(first) {
            return Duration::from_secs(1);
        }
        #[cfg(test)]
        if let Some(f) = &self.fixture {
            return f.lock().unwrap().first_probe.unwrap_or(Duration::from_secs(1));
        }
        first_probe_delay(&mut rand::rng())
    }

    // Ends a backoff early: an IPv4 default route appearing, a wall-clock step, or recovery_retry.
    // One /proc/net/route read and two clock reads per sample while a backoff sleeps.
    async fn woken(&self, earliest: tokio::time::Instant) {
        let mut first = true;
        let mut next = tokio::time::Instant::now();
        let mut sampled_after_floor = self.min_delay.is_zero();
        loop {
            tokio::select! {biased; _=self.expedite.notified()=>return, _=tokio::time::sleep_until(next)=>{}}
            let sampled_at = tokio::time::Instant::now();
            let up=self.network_up();
            let was_offline=self.offline.swap(!up,Ordering::Relaxed);
            let skew=self.skew_ms();
            let stepped = {
                let mut last = self.skew_lock();
                let changed = skew.abs_diff(*last) > CLOCK_STEP_MS as u64;
                if changed { *last = skew; }
                changed
            };
            // A transition first seen at the deadline could predate it.
            // Require a baseline sample at or after the provider minimum
            // before a route or clock change can shorten the spread.
            if sampled_after_floor && (stepped || (up && was_offline)) {
                return;
            }
            sampled_after_floor = sampled_at >= earliest;
            next = sampled_at + self.probe_delay(&mut first);
        }
    }
    /// A manual retry wakes a backoff subject to the provider minimum.
    /// An attempt already running is left alone (false).
    pub fn retry_now(&self)->bool {
        let waiting=self.backoff_until.lock().unwrap_or_else(|e|e.into_inner()).is_some();
        if waiting {self.expedite.notify_one();}
        waiting
    }
    pub fn expedited(&self)->bool {self.intent.lock().unwrap_or_else(|e|e.into_inner()).expedited}
    pub fn hint(&self)->Hint {
        let until=*self.backoff_until.lock().unwrap_or_else(|e|e.into_inner());
        Hint{reason:None,attempts:None,retry_after_ms:None,waiting_for_network:self.offline.load(Ordering::Relaxed),
            retry_in_ms:until.map_or(0,|d|d.saturating_duration_since(tokio::time::Instant::now()).as_millis() as u64)}
    }
    fn network_up(&self)->bool {
        #[cfg(test)]
        if let Some(f)=&self.fixture {
            let f=f.lock().unwrap_or_else(|e|e.into_inner());
            if let (None,Some(table))=(f.network,&f.route_table) {return network_usable(table,|_|f.operstate.clone());}
            return f.network.unwrap_or(true);
        }
        // Standalone fixture binaries run with loopback only. Their synthetic
        // sessions must not wait for an external route that host_only forbids.
        #[cfg(all(not(test), feature = "qualification"))]
        if self.fixture.is_some() { return true; }
        network_usable(&std::fs::read_to_string("/proc/net/route").unwrap_or_default(),
            |iface|std::fs::read_to_string(format!("/sys/class/net/{iface}/operstate")).ok())
    }
    fn clock_untrusted(&self)->bool {
        // Synthetic tests never depend on the host's current wall time.
        #[cfg(test)]
        if let Some(f)=&self.fixture {return f.lock().unwrap_or_else(|e|e.into_inner()).clock_untrusted;}
        #[cfg(all(not(test), feature = "qualification"))]
        if self.fixture.is_some() {return false;}
        diagnostics::clock_untrusted()
    }
    // Wall minus monotonic time. Only its change matters: a step means the wall clock was set.
    fn skew_ms(&self)->i64 {
        #[cfg(test)]
        if let Some(f)=&self.fixture {return f.lock().unwrap_or_else(|e|e.into_inner()).clock_step_ms;}
        static ANCHOR: OnceLock<std::time::Instant> = OnceLock::new();
        let mono=ANCHOR.get_or_init(std::time::Instant::now).elapsed().as_millis() as i64;
        let wall=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0,|d|d.as_millis() as i64);
        wall-mono
    }
    async fn wait_ready(&self, cancel: &mut crate::Cancellation) -> Result<()> {
        // Keep the same IPC instance while DHCP or the boot clock is pending.
        // The provider backoff (including Retry-After) has already completed.
        // Local readiness checks are not failed authentication attempts.
        let mut first = true;
        loop {
            let up = self.network_up();
            self.offline.store(!up, Ordering::Relaxed);
            if up && !self.clock_untrusted() { break; }

            let next = tokio::time::Instant::now() + self.probe_delay(&mut first);
            *self.backoff_until.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
            let interrupted = tokio::select! { biased;
                _ = self.interrupted() => true,
                _ = cancel.as_mut() => true,
                _ = self.expedite.notified() => false,
                _ = tokio::time::sleep_until(next) => false,
            };
            *self.backoff_until.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if interrupted { return Err(Failure::new("session_recovery", 1)); }
            self.intent.lock().unwrap_or_else(|e| e.into_inner()).expedited = true;
            *self.skew_lock() = self.skew_ms();
        }
        Ok(())
    }
    pub async fn authenticate(&self, original: &Payload, cancel: &mut crate::Cancellation) -> Result<Authenticated> {
        self.wait_ready(cancel).await?;
        // Never move the only reusable credential out of retained original Payload.
        let credentials=crate::owned_credentials::OwnedCredentials::new(original.credentials.clone());
        #[cfg(any(test, feature = "qualification"))]
        if let Some(f)=&self.fixture {
            crate::host_only(true)?;
            let (fail,refuse)={let mut f=f.lock().unwrap_or_else(|e|e.into_inner());f.attempts+=1;let fail=f.transient_failures>0;if fail{f.transient_failures-=1;}(fail,f.refuse)};
            let operation=async {
                tokio::time::sleep(Duration::from_millis(25)).await;
                if fail { return Err(Failure::core("access_point",librespot_core::Error::unavailable(std::io::Error::from(std::io::ErrorKind::ConnectionRefused)))); }
                if refuse { return Err(Failure::new("access_point",16)); }
                let session=memory_session(config(Some(&original.device_id))?)?;
                session.0.set_username(&original.native_username);
                let mut f=f.lock().unwrap_or_else(|e|e.into_inner());f.sessions+=1;f.active=Some(session.0.clone());drop(f);
                drop(credentials);
                Ok(Authenticated { session:Some(session),payload:fixture_payload() })
            };
            return tokio::select! {biased; _=self.interrupted()=>Err(Failure::new("session_recovery",1)), result=crate::bounded("enrollment_auth",75,operation,cancel)=>result};
        }
        {
            tokio::select! {biased;
                _=self.interrupted()=>Err(Failure::new("session_recovery",1)),
                result=super::authenticate(credentials,config(Some(&original.device_id))?,"session_recovery",cancel)=>result,
            }
        }
    }
}
pub(super) fn restore_position(view:super::PlaybackView)->u32 {
    view.position_ms.min(view.duration_ms.map_or(u32::MAX,|d|d.saturating_sub(1)) as u64) as u32
}
pub(super) fn recovering(s: &mut State) {
    s.clear(); s.grant_present=false; s.enrollment_allowed=false;
    s.private=None; s.authorization.id=0; s.authorization.phase="idle";
    s.authorization.phone_url.clear();s.authorization.remaining_ms=0;s.authorization.cancelable=false;
    s.phase="recovering";s.error=None;s.busy=true;s.work=WorkKind::Recovery;
}
pub(super) fn retryable(error: &Failure) -> bool {
    error.saved_auth_retry
}
pub(super) fn restore_retryable(error:&Failure)->bool {
    matches!(error.phase,"scratch_memory"|"metadata"|"audio_key"|"audio_file"|"playback"|"track_prepare"|"resident_playback"|"session_recovery")
        && (matches!(error.kind,4|14) || matches!(error.recovery_reason,RecoveryReason::Dns|RecoveryReason::Unreachable|RecoveryReason::Clock|RecoveryReason::RateLimited|RecoveryReason::ServerError))
        || error.kind==10 && matches!(error.phase,"metadata"|"audio_key"|"audio_file")
}
// /proc/net/route (hex fields): Iface Destination Gateway Flags RefCnt Use Metric Mask ...
// The interfaces of up (RTF_UP) IPv4 default routes: destination and mask zero.
pub(super) fn default_routes(table:&str)->impl Iterator<Item=&str> {
    table.lines().skip(1).filter_map(|line|{
        let mut fields = line.split_ascii_whitespace();
        let iface = fields.next()?;
        let destination = fields.next()?;
        let flags = u32::from_str_radix(fields.nth(1)?, 16).ok()?;
        let mask = fields.nth(3)?;
        (destination == "00000000" && mask == "00000000" && flags & 1 != 0).then_some(iface)
    })
}
// Usable: a default route whose interface is operationally up. A wpa_supplicant disconnect keeps udhcpc's
// route and the carrier; only operstate turns "dormant" until it reassociates. "unknown" (drivers that do not
// report) and an unreadable operstate count as up; dormant/down/lowerlayerdown/notpresent/testing do not.
pub(super) fn network_usable(table:&str,mut operstate:impl FnMut(&str)->Option<String>)->bool {
    default_routes(table).any(|iface|{
        let name=!iface.is_empty() && iface!="." && iface!=".." && iface.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'.'|b'-'|b'_'));
        name && operstate(iface).is_none_or(|state|matches!(state.trim(),"up"|"unknown"))
    })
}
fn first_probe_delay(rng: &mut impl rand::Rng) -> Duration {
    Duration::from_millis(rng.random_range(1..=1000))
}

pub(super) fn scheduled_delay(provider_minimum: Duration, jitter: Duration) -> Duration {
    // A shared minimum must not collapse every shorter sample onto the
    // same deadline. Both terms are capped at 30 s, so STATUS fits 60 s.
    provider_minimum + jitter
}

pub(super) fn next_delay(previous: Duration) -> (Duration,Duration) {
    use rand::Rng;
    let ceiling=if previous.is_zero() {Duration::from_secs(1)}else{previous.saturating_mul(2).min(Duration::from_secs(30))};
    let delay=Duration::from_millis(rand::rng().random_range(0..=ceiling.as_millis() as u64));
    (ceiling,delay)
}

#[cfg(test)]
mod wifi_resume_tests {
    use super::*;
    use super::super::{queue_actor,Row,PlaybackView,Stats,Request,dispatch};
    fn fixture(paused:bool)->(Shared,Context,watch::Sender<bool>) {
        let (global_tx,global)=watch::channel(false);let(local,_)=watch::channel(false);
        let c=Context::new(None,Duration::from_millis(1),None,global,local);
        let mut s=State::new("a".repeat(32),20);
        s.queue.enabled=true;s.grant_present=true;s.playback_enabled=true;
        s.playback=PlaybackView{phase:if paused{"paused"}else{"playing"},generation:7,position_ms:12345,..Default::default()};
        s.tracks_mut().push(Row{art:Default::default(),uri:"spotify:track:0000000000000000000001".into(),title:"Synthetic".into(),artist:"Synthetic".into(),duration_ms:Some(30000)});
        queue_actor::seed(&mut s,0,None,None).ok().unwrap();
        let session=librespot_core::Session::new(librespot_core::config::SessionConfig::default(),None);
        session.shutdown();s.active_session=Some(session);
        (Arc::new(Mutex::new(s)),c,global_tx)
    }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn wifi_restore_cancels_pending_helper_without_waiting_for_timeout() {
        for case in ["stop", "logout", "expired", "invalidated", "shutdown"] {
            let (state, context, global) = fixture(false);
            assert!(context.observe_invalid(&state));
            context.local_stop.send_replace(false);
            let context = Arc::new(context);
            let worker = context.clone();
            let (reply, wait) = tokio::sync::oneshot::channel::<bool>();
            let (started, ready) = tokio::sync::oneshot::channel();
            let restore = tokio::spawn(async move {
                worker.during_restore(async {
                    started.send(()).unwrap();
                    let _ = wait.await;
                    Ok(())
                }).await
            });
            ready.await.unwrap();
            let start = tokio::time::Instant::now();
            match case {
                "stop" => context.request_stop(),
                "logout" => { assert!(context.request_logout()); }
                "expired" => {
                    context.resume.lock().unwrap().saved.as_mut().unwrap().deadline = start;
                    context.expire_resume(&mut state.lock().unwrap());
                }
                "invalidated" => { context.local_stop.send_replace(true); }
                "shutdown" => { global.send_replace(true); }
                _ => unreachable!(),
            }
            let result = tokio::time::timeout(Duration::from_millis(50), restore).await
                .unwrap_or_else(|_| panic!("{case} left the helper request alive")).unwrap();
            assert!(result.is_err() && reply.is_closed(), "{case}");
            assert_eq!(start.elapsed(), Duration::ZERO, "{case} polled a timer");
            // Cancellation before the first poll must also beat a ready helper.
            let result: Result<()> = context.during_restore(async { panic!("started after {case}") }).await;
            assert!(result.is_err());
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_snapshot_preserves_position_pause_context_and_fresh_generation() {
        for paused in [false,true] {
            let(s,c,_global)=fixture(paused);assert!(c.observe_invalid(&s));
            let mut saved=c.resume.lock().unwrap().saved.take().unwrap();
            assert_eq!(saved.view.position_ms,12345);assert_eq!(saved.view.phase,if paused{"paused"}else{"playing"});
            assert_eq!(queue_actor::resume_uri(&saved.queue),Some("spotify:track:0000000000000000000001"));
            assert!(queue_actor::restored(&mut saved.queue,7).is_err());
            queue_actor::restored(&mut saved.queue,8).ok().unwrap();
        }
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn wifi_network_auth_failures_preserve_budget_and_saved_position() {
        let(s,mut c,_global)=fixture(false);let f=Arc::new(Mutex::new(Fixture{transient_failures:6,..Default::default()}));
        c.fixture=Some(f.clone());let c=Arc::new(c);
        s.lock().unwrap().recovery_context=Some(c.clone());assert!(c.observe_invalid(&s));
        let start=tokio::time::Instant::now();
        for _ in 0..6 {
            let mut cancel:crate::Cancellation=Box::pin(std::future::pending());
            let error=c.authenticate(&fixture_payload(),&mut cancel).await.err().unwrap();
            assert!(retryable(&error));
            tokio::time::advance((RESUME_LIMIT-Duration::from_secs(1))/6).await;
            c.expire_resume(&mut s.lock().unwrap());
            s.lock().unwrap().refresh();assert!(s.lock().unwrap().reconnecting);
            assert!(c.resume_pending());assert!(!c.resume_exhausted());
            assert_eq!(c.resume.lock().unwrap().saved.as_ref().unwrap().attempts,0);
        }
        assert!(start.elapsed()>=RESUME_LIMIT-Duration::from_secs(1));
        assert!(start.elapsed()<RESUME_LIMIT);
        let mut cancel:crate::Cancellation=Box::pin(std::future::pending());
        assert!(c.authenticate(&fixture_payload(),&mut cancel).await.is_ok());
        assert!(c.resume_attempt());
        let view=c.fixture_restore(&s).await.ok().unwrap().unwrap();
        assert_eq!(view.phase,"paused");assert_eq!(view.position_ms,12345);
        assert_eq!(f.lock().unwrap().restore_calls,1);
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn wifi_ready_policy_and_unpause_expiry_boundary() {
        for (elapsed,phase) in [(AUTO_PLAY_LIMIT-Duration::from_millis(1),"playing"),
            (AUTO_PLAY_LIMIT,"playing"),(AUTO_PLAY_LIMIT+Duration::from_millis(1),"paused")] {
            let(s,c,_global)=fixture(false);assert!(c.observe_invalid(&s));
            tokio::time::advance(elapsed).await;
            assert_eq!(c.resume.lock().unwrap().saved.as_mut().unwrap().ready_phase(),phase);
        }
        let(s,c,_global)=fixture(false);assert!(c.observe_invalid(&s));
        assert!(c.resume_attempt());
        c.resume.lock().unwrap().saved.as_mut().unwrap().play_sent=true;
        tokio::time::advance(RESUME_LIMIT).await;
        c.expire_resume(&mut s.lock().unwrap());assert!(c.resume_pending());
        c.refund_resume_attempt();
        assert_eq!(c.resume.lock().unwrap().saved.as_ref().unwrap().attempts,0);
        c.expire_resume(&mut s.lock().unwrap());assert!(!c.resume_pending());
        let(s,c,_global)=fixture(false);assert!(c.observe_invalid(&s));
        c.request_logout();c.expire_resume(&mut s.lock().unwrap());
        assert!(c.resume.lock().unwrap().failed.is_none());
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn wifi_failed_unpause_retry_restores_paused_and_keeps_deadline() {
        for expire in [false,true] {
            let(s,c,_global)=fixture(false);assert!(c.observe_invalid(&s));assert!(c.resume_attempt());
            c.resume.lock().unwrap().saved.as_mut().unwrap().play_sent=true;
            let error=Failure::new("resident_playback",4);assert!(restore_retryable(&error));
            c.restore_failed();assert!(!c.resume.lock().unwrap().saved.as_ref().unwrap().play_sent);c.mark_retry();
            tokio::time::advance(if expire {RESUME_LIMIT}else{AUTO_PLAY_LIMIT+Duration::from_secs(1)}).await;
            c.expire_resume(&mut s.lock().unwrap());
            if expire {assert!(!c.resume_pending());assert!(s.lock().unwrap().playback.failed);}
            else {
                assert!(c.resume_attempt());
                let mut resume=c.resume.lock().unwrap();let saved=resume.saved.as_mut().unwrap();
                assert!(!saved.play_sent);assert_eq!(saved.ready_phase(),"paused");
                saved.play_sent=true;drop(resume);
                assert!(c.resume_attempt());assert!(!c.resume.lock().unwrap().saved.as_ref().unwrap().play_sent);
            }
        }
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn wifi_explicit_play_refreshes_auto_play_window_and_pause_wins() {
        for pause in [false,true] {
            let(s,c,_global)=fixture(false);assert!(c.observe_invalid(&s));
            tokio::time::advance(AUTO_PLAY_LIMIT+Duration::from_secs(1)).await;
            c.set_resume_paused(false).unwrap();
            tokio::time::advance(AUTO_PLAY_LIMIT).await;
            if pause {c.set_resume_paused(true).unwrap();}
            assert_eq!(c.resume.lock().unwrap().saved.as_mut().unwrap().ready_phase(),if pause {"paused"}else{"playing"});
            tokio::time::advance(Duration::from_millis(1)).await;
            assert_eq!(c.resume.lock().unwrap().saved.as_mut().unwrap().ready_phase(),"paused");
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_stop_then_new_song_rearms_but_stopped_playback_does_not() {
        for new_song in [false,true] {
            let(s,c,_global)=fixture(false);let c=Arc::new(c);
            s.lock().unwrap().recovery_context=Some(c.clone());c.request_stop();
            {let mut state=s.lock().unwrap();
                state.playback.phase="stopped";state.queue.reset();state.last_active=None;
                if new_song {
                    state.playback=PlaybackView{phase:"playing",generation:8,position_ms:42,..Default::default()};
                    queue_actor::seed(&mut state,0,None,None).ok().unwrap();
                }
            }
            assert!(c.observe_invalid(&s));assert_eq!(c.resume_pending(),new_song);
            if new_song {
                assert!(!c.resume.lock().unwrap().canceled);assert!(c.resume_attempt());
                let mut resume=c.resume.lock().unwrap();let saved=resume.saved.as_mut().unwrap();
                assert_eq!(saved.ready_phase(),"playing");assert_eq!(saved.view.position_ms,42);
                queue_actor::restored(&mut saved.queue,9).ok().unwrap();
            }
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_stop_does_not_rearm_from_old_active_observation() {
        let(s,c,_global)=fixture(false);c.request_stop();
        // Stop may precede the old player's final callback. Only new playback
        // admission/completion may reset cancellation, never this observation.
        assert!(c.observe_invalid(&s));assert!(!c.resume_pending());
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn wifi_resume_wall_time_expires_without_stopping_authentication() {
        let(s,mut c,_global)=fixture(false);
        c.fixture=Some(Arc::new(Mutex::new(Fixture::default())));let c=Arc::new(c);
        s.lock().unwrap().recovery_context=Some(c.clone());assert!(c.observe_invalid(&s));
        s.lock().unwrap().refresh();assert!(s.lock().unwrap().reconnecting);
        tokio::time::advance(RESUME_LIMIT-Duration::from_millis(1)).await;
        c.expire_resume(&mut s.lock().unwrap());assert!(c.resume_pending());
        tokio::time::advance(Duration::from_millis(1)).await;
        c.expire_resume(&mut s.lock().unwrap());
        let state=s.lock().unwrap();assert!(state.playback.failed);assert_eq!(state.playback.phase,"failed");
        assert!(!state.reconnecting);drop(state);assert!(!c.resume_pending());
        let mut cancel:crate::Cancellation=Box::pin(std::future::pending());
        assert!(c.authenticate(&fixture_payload(),&mut cancel).await.is_ok());
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_stop_logout_and_shutdown_cancel_resume_with_existing_fences() {
        for command in ["stop","logout"] {
            let(s,c,_global)=fixture(true);assert!(c.observe_invalid(&s));let c=Arc::new(c);
            s.lock().unwrap().recovery_context=Some(c.clone());
            let(jobs,_)=tokio::sync::mpsc::channel(1);let(controls,_)=tokio::sync::mpsc::channel(1);let(cancel,_)=watch::channel(None);
            let stats=Arc::new(Mutex::new(Stats::default()));
            let send=|instance:&str,generation:u64| {
                let req:Request=serde_json::from_value(serde_json::json!({"v":8,"command":command,"instance_id":instance,"generation":generation})).unwrap();
                dispatch(req,&s,&jobs,&controls,&cancel,&stats)
            };
            assert_eq!(send(&"b".repeat(32),7)["error"],"stale_instance");assert!(c.resume_pending());
            assert_eq!(send(&"a".repeat(32),6)["error"],"stale_playback");assert!(c.resume_pending());
            let reply=send(&"a".repeat(32),7);assert_eq!(reply["accepted"],true);assert!(!c.resume_pending());
            assert!(c.resume.lock().unwrap().canceled);
        }
        let(s,c,global)=fixture(false);assert!(c.observe_invalid(&s));let c=Arc::new(c);
        global.send_replace(true);
        s.lock().unwrap().recovery_context=Some(c.clone());s.lock().unwrap().fence_shutdown();
        assert!(!c.resume_pending());assert!(!c.observe_invalid(&s));
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_no_snapshot_for_stopped_or_inflight_playback() {
        for phase in ["stopped","ended","idle","loading"] {
            let(s,c,_global)=fixture(false);s.lock().unwrap().playback.phase=phase;
            assert!(c.observe_invalid(&s));assert!(!c.resume_pending());
        }
        for load_queued in [false,true] {
            let(s,c,_global)=fixture(false);
            {let mut state=s.lock().unwrap();state.load_queued=load_queued;if !load_queued {state.work=WorkKind::Select;}}
            assert!(c.observe_invalid(&s));assert!(!c.resume_pending());
        }
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn wifi_pause_and_stop_keep_instance_generation_and_shutdown_fences() {
        let(s,c,_global)=fixture(false);assert!(c.observe_invalid(&s));let c=Arc::new(c);
        s.lock().unwrap().recovery_context=Some(c.clone());
        let(jobs,_)=tokio::sync::mpsc::channel(1);let(controls,_)=tokio::sync::mpsc::channel(1);let(cancel,_)=watch::channel(None);
        let stats=Arc::new(Mutex::new(Stats::default()));
        let send=|command:&str,instance:&str,generation:u64| {
            let req:Request=serde_json::from_value(serde_json::json!({"v":8,"command":command,"instance_id":instance,"generation":generation})).unwrap();
            dispatch(req,&s,&jobs,&controls,&cancel,&stats)
        };
        tokio::time::advance(Duration::from_secs(100)).await;
        c.expire_resume(&mut s.lock().unwrap());
        assert_eq!(send("pause",&"b".repeat(32),7)["error"],"stale_instance");
        assert_eq!(send("pause",&"a".repeat(32),6)["error"],"stale_playback");
        assert_eq!(send("pause",&"a".repeat(32),7)["accepted"],true);
        assert_eq!(c.resume.lock().unwrap().saved.as_ref().unwrap().view.phase,"paused");
        s.lock().unwrap().playback.generation=8;
        assert_eq!(send("resume",&"a".repeat(32),7)["accepted"],true);
        assert_eq!(send("pause",&"a".repeat(32),7)["accepted"],true);
        assert_eq!(send("pause",&"a".repeat(32),6)["error"],"stale_playback");
        assert_eq!(send("stop",&"a".repeat(32),7)["accepted"],true);
        assert!(!c.resume_pending());
        s.lock().unwrap().mutations_closed=true;
        assert_eq!(send("stop",&"a".repeat(32),8)["error"],"busy");
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_player_failure_and_session_invalidation_in_either_order() {
        for player_first in [false,true] {
            let(s,c,_global)=fixture(false);
            if player_first {
                let mut state=s.lock().unwrap();
                state.refresh();
                state.playback.failed=true;state.playback.phase="failed";
                state.refresh();
            }
            assert!(c.observe_invalid(&s));
            let mut resume=c.resume.lock().unwrap();let saved=resume.saved.as_mut().unwrap();
            assert_eq!(saved.view.position_ms,12345);
            assert!(queue_actor::restored(&mut saved.queue,8).is_ok());
        }
    }
    // Review round 2: A fails with a recent last_active snapshot; X is selected, and the Select job's
    // preparation fails before a replacement Player generation exists (failed Player retired, helper refused).
    #[tokio::test(flavor="current_thread")]
    async fn wifi_accepted_select_is_never_replaced_by_the_previous_failed_track() {
        for select in [false,true] {
            let(s,c,_global)=fixture(true);
            let session=librespot_core::Session::new(librespot_core::config::SessionConfig::default(),None);
            let mut player=super::super::ResidentPlayer::new_after(session.clone(),5).ok().unwrap();
            player.enqueue_strict_ogg_fixture_inner(crate::strict_ogg_fixtures::raw_encoded(),None,false,1200,true).ok().unwrap().await.unwrap().unwrap();
            let mut cancel:crate::Cancellation=Box::pin(std::future::pending());
            player.wait_restore(true,&mut cancel).await.ok().unwrap();
            {
                let mut state=s.lock().unwrap();state.busy=false;state.work=WorkKind::None;
                state.active_session=Some(session.clone());state.playback_handle=Some(player.handle());
                state.playback=player.handle().snapshot().ok().unwrap();
                state.tracks_mut()[0].uri=crate::playback::TRACK.into();
                state.tracks_mut().push(Row{art:Default::default(),uri:"spotify:track:0000000000000000000009".into(),title:"X".into(),artist:"Synthetic".into(),duration_ms:Some(30000)});
                queue_actor::seed(&mut state,0,None,None).ok().unwrap();
                state.refresh();assert!(state.last_active.is_some());
                player.handle().latch_failure();state.refresh();
                assert!(state.playback.failed&&state.last_active.is_some(),"the failed track keeps its five-second snapshot");
            }
            if select {
                let(jobs,mut queued)=tokio::sync::mpsc::channel(1);let(controls,_)=tokio::sync::mpsc::channel(1);let(cancel_tx,_)=watch::channel(None);
                let generation=s.lock().unwrap().generation;
                let req:Request=serde_json::from_value(serde_json::json!({"v":7,"command":"select","generation":generation,"index":1})).unwrap();
                let reply=dispatch(req,&s,&jobs,&controls,&cancel_tx,&Arc::new(Mutex::new(Stats::default())));
                assert_eq!(reply["accepted"],true,"{reply}");assert!(queued.try_recv().is_ok());
                // the Select job: retire the failed Player (no replacement generation yet) ...
                player.retire_playback().await.ok().unwrap();
                let mut state=s.lock().unwrap();state.playback=player.handle().snapshot().ok().unwrap();state.playback_handle=None;
                // ... then managed_audio::ensure_available() refuses; the job settles with its error (worker_cycle)
                state.busy=false;state.load_queued=false;state.work=WorkKind::None;state.playback_failed();state.refresh();
            }
            session.shutdown();assert!(c.observe_invalid(&s));
            if select {
                assert!(!c.resume_pending(),"the previous track never replaces the accepted Select");
                assert!(c.resume.lock().unwrap().failed.is_some_and(|v|v.failed),"surfaced as failed, not idle");
            } else {
                assert_eq!(queue_actor::resume_uri(&c.resume.lock().unwrap().saved.as_ref().unwrap().queue),Some(crate::playback::TRACK));
            }
            let _=player.close_invalidated().await;
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_refresh_expires_failed_snapshot_and_rejects_select() {
        for (age,selected,resumes) in [(0,false,true),(6,false,false),(0,true,false)] {
            let(s,c,_global)=fixture(true);
            let session=librespot_core::Session::new(librespot_core::config::SessionConfig::default(),None);
            let mut player=super::super::ResidentPlayer::new_after(session.clone(),5).ok().unwrap();
            let loaded=player.enqueue_strict_ogg_fixture_inner(crate::strict_ogg_fixtures::raw_encoded(),None,false,1200,true).ok().unwrap();
            loaded.await.unwrap().unwrap();
            let mut cancel:crate::Cancellation=Box::pin(std::future::pending());
            player.wait_restore(true,&mut cancel).await.ok().unwrap();
            {
                let mut state=s.lock().unwrap();state.active_session=Some(session.clone());state.playback_handle=Some(player.handle());
                state.playback=player.handle().snapshot().ok().unwrap();
                state.tracks_mut()[0].uri=crate::playback::TRACK.into();queue_actor::seed(&mut state,0,None,None).ok().unwrap();
                state.refresh();assert!(state.last_active.is_some());
                player.handle().latch_failure();state.refresh();
                assert!(state.first_failed.is_some());
                state.first_failed=Some(tokio::time::Instant::now()-Duration::from_secs(age));
                state.refresh();
                if age>5 {assert!(state.last_active.is_none());}
                if selected {state.load_queued=true;state.work=WorkKind::Select;}
            }
            session.shutdown();assert!(c.observe_invalid(&s));assert_eq!(c.resume_pending(),resumes);
            // A terminal output fence is not a qualified invalidation STOP.
            assert!(player.close_invalidated().await.is_err());
            player.retire_playback().await.ok().unwrap();
        }
    }
    #[test]
    fn wifi_restore_position_is_bounded() {
        for (position,duration,want) in [(12345,Some(30000),12345),(30000,Some(30000),29999),
            (u64::MAX,Some(0),0),(u64::MAX,None,u32::MAX)] {
            assert_eq!(restore_position(PlaybackView{position_ms:position,duration_ms:duration,..Default::default()}),want);
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_stop_without_replacement_settles_and_disarms() {
        let(s,c,_global)=fixture(false);assert!(c.observe_invalid(&s));let c=Arc::new(c);
        s.lock().unwrap().recovery_context=Some(c.clone());
        let(jobs,_)=tokio::sync::mpsc::channel(1);let(controls,_)=tokio::sync::mpsc::channel(1);let(cancel,_)=watch::channel(None);
        let stats=Arc::new(Mutex::new(Stats::default()));
        let req:Request=serde_json::from_value(serde_json::json!({"v":8,"command":"stop","instance_id":"a".repeat(32),"generation":7})).unwrap();
        assert_eq!(dispatch(req,&s,&jobs,&controls,&cancel,&stats)["accepted"],true);
        let mut state=s.lock().unwrap();state.refresh();
        assert_eq!(state.playback.phase,"stopped");assert!(!state.busy&&!state.reconnecting&&!state.playback.sink_running);
        assert!(queue_actor::resume_uri(&state.queue).is_none());assert!(!c.resume_pending());
    }
    #[test]
    fn wifi_restore_only_retries_network_failures() {
        for (phase,kind,retry) in [("queue_stale",9,false),("track_unavailable",14,false),("metadata",3,false),
            ("metadata",10,true),("audio_key",10,true),("audio_file",10,true),
            ("resident_playback",10,false),("track_prepare",10,false),("scratch_memory",10,false),
            ("scratch_memory",14,true),("metadata",14,true),("audio_key",4,true),("track_prepare",4,true),("resident_playback",9,false)] {
            assert_eq!(restore_retryable(&Failure::new(phase,kind)),retry);
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_real_epoch_handoff_restore_retry_exhaustion_and_controls() {
        // Settings are process-wide. Run the integration driver in an isolated
        // test process so the rest of the native suite retains its own policy.
        if std::env::var_os("DISC_WIFI_TEST_CHILD").is_none() {
            let result=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","enrollment::session_recovery::wifi_resume_tests::wifi_real_epoch_handoff_restore_retry_exhaustion_and_controls","--nocapture"])
                .env("DISC_WIFI_TEST_CHILD","1").env("DISC_PLAYBACK_DIAGNOSTIC","1").output().unwrap();
            let diagnostics=String::from_utf8_lossy(&result.stderr);
            for phase in ["metadata","audio_key","audio_file"] {
                assert!(diagnostics.lines().filter_map(|line|serde_json::from_str::<serde_json::Value>(line).ok())
                    .any(|event|event["event"]=="disc_playback_contained_v1"&&event["phase"]==phase&&event["kind"]==10));
            }
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));return;
        }
        use std::os::unix::fs::PermissionsExt;
        // Explicit tmpfs keeps this fixture independent of the host TMPDIR mount.
        let root=std::path::PathBuf::from("/dev/shm").join(format!("disc-wifi-{}",std::process::id()));
        for path in [root.clone(),root.join("vault"),root.join("scratch")] {
            std::fs::create_dir(&path).unwrap();std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let config=crate::service_config::Settings{state_dir:root.clone(),vault_dir:root.join("vault"),scratch_dir:root.join("scratch"),
            catalog_socket:root.join("catalog.sock"),audio_socket:root.join("audio.sock"),audio_helper:root.join("helper"),
            manage_audio_helper:false,discard_audio:true,persistent:true};
        assert!(crate::service_config::install(config).is_ok());
        for case in ["restore","paused","pause_load","stop_load","logout_load","invalid","metadata","track_unavailable","scratch_memory","network","metadata_aborted","audio_key_aborted","audio_file_aborted","aborted_exhausted","exhausted","offline","pause_offline","stop_offline","expiry_auth","expiry_load","expiry_preflight","expiry_publish","long_restore","unpause_expiry","unpause_timeout_late","unpause_timeout_expired","invalid_many","auth_refusal","wake","retry_now","ended","ended_late"] {
            librespot_core::disc_eprintln!("Wi-Fi regression case: {case}");
            let vault=Vault::open(crate::service_config::vault_dir()).ok().unwrap();
            assert!(vault.save(&fixture_payload()).is_ok());drop(vault);
            let f=Arc::new(Mutex::new(Fixture{skip_player:true,paging:true,real_restore:matches!(case,"expiry_preflight"|"unpause_expiry"|"unpause_timeout_late"|"unpause_timeout_expired"),..Default::default()}));
            let (global_tx,global)=watch::channel(false);
            let counts=Arc::new(Mutex::new(Stats::default()));
            // Both futures on the heap: the debug-build epoch future is large and the case list keeps growing.
            let mut service=Box::pin(super::super::supervise_epochs(counts,Some(f.clone()),global));
            let mut driver=Box::pin(async {
                async fn until(mut predicate:impl FnMut()->bool) {
                    let end=tokio::time::Instant::now()+Duration::from_secs(75);
                    while !predicate() {assert!(tokio::time::Instant::now()<end,"fixture timed out");tokio::time::sleep(Duration::from_millis(5)).await;}
                }
                let current=||f.lock().unwrap().epoch_states.last().cloned();
                until(||current().is_some_and(|s|s.lock().unwrap().grant_present)).await;
                let initial=current().unwrap();
                {
                    let mut s=initial.lock().unwrap();s.queue.enabled=true;
                    s.playback=PlaybackView{phase:if case=="paused" {"paused"}else{"playing"},generation:7,position_ms:if case.starts_with("unpause_") {1200}else{12345},..Default::default()};
                    s.tracks_mut().push(super::super::Row{art:Default::default(),uri:"spotify:track:0000000000000000000001".into(),title:"Synthetic".into(),artist:"Synthetic".into(),duration_ms:Some(30000)});
                    if case.starts_with("ended") {s.tracks_mut().push(super::super::Row{art:Default::default(),uri:NEXT.into(),title:"Next".into(),artist:"Synthetic".into(),duration_ms:Some(31000)});}
                    assert!(queue_actor::seed(&mut s,0,None,None).is_ok());
                    if case.starts_with("ended") {
                        // Track 1 ends from the RAM spool inside the outage; its natural step is admitted before the AP loss is seen.
                        s.playback.phase="stopped";
                        assert!(queue_actor::reserve_natural(&mut s,completed(7)).is_some());
                        if case=="ended_late" {s.queue.age_boundary(AUTO_PLAY_LIMIT+Duration::from_secs(1));}
                    }
                }
                let (gate_tx,gate_rx)=tokio::sync::oneshot::channel();
                {
                    let mut fixture=f.lock().unwrap();fixture.restore_gate=Some(gate_rx);
                    match case {
                        "invalid"=>fixture.restore_faults.push_back("invalid"),
                        "invalid_many"=>fixture.restore_faults.extend(["invalid";4]),
                        "metadata"|"track_unavailable"|"scratch_memory"=>fixture.restore_faults.push_back(case),
                        "network"=>fixture.restore_faults.push_back("audio_key"),
                        "metadata_aborted"|"audio_key_aborted"|"audio_file_aborted"=>fixture.restore_faults.push_back(case),
                        "aborted_exhausted"=>fixture.restore_faults.extend(["audio_key_aborted";3]),
                        "exhausted"=>fixture.restore_faults.extend(["audio_key";3]),
                        "offline"=>{fixture.transient_failures=3;fixture.restore_faults.push_back("audio_key");},
                        "pause_offline"|"stop_offline"=>fixture.transient_failures=3,
                        "expiry_auth"=>fixture.transient_failures=1000,
                        "wake"=>{fixture.network=Some(false);fixture.transient_failures=1;},
                        "retry_now"=>fixture.transient_failures=3,
                        "auth_refusal"=>fixture.refuse=true,
                        _=>{},
                    }
                }
                initial.lock().unwrap().active_session.as_ref().unwrap().shutdown();
                until(||f.lock().unwrap().epoch_states.len()>1).await;
                let second=current().unwrap();
                {
                    let s=second.lock().unwrap();assert!(s.reconnecting,"{case}: intent lost at epoch fence");
                    let ended=case.starts_with("ended");
                    assert_eq!(queue_actor::resume_uri(&s.queue),Some(if ended {NEXT}else{"spotify:track:0000000000000000000001"}));
                    assert_eq!(s.playback.position_ms,if case.starts_with("unpause_") {1200}else if ended {0}else{12345});
                }
                if case=="auth_refusal" {
                    until(||current().is_some_and(|s|s.lock().unwrap().phase=="signed_out")).await;
                    let latest=current().unwrap();let s=latest.lock().unwrap();
                    assert_eq!(s.error,Some("credentials_refused"));assert!(s.enrollment_allowed);assert!(!s.busy);drop(s);
                    assert!(!current_resume_pending(&f));return;
                }
                if matches!(case,"wake"|"retry_now") {
                    if case=="wake" {
                        tokio::time::sleep(Duration::from_millis(3250)).await;
                        assert!(Arc::ptr_eq(&second, &current().unwrap()), "offline wait rebound the socket");
                        assert_eq!(f.lock().unwrap().attempts,1,"offline recovery must not start authentication");
                        f.lock().unwrap().network=Some(true);
                    }
                    else {
                        // attempt 1 was the initial sign-in; 2 and 3 are failed recoveries
                        until(||f.lock().unwrap().attempts>=3).await;
                        // The third backoff (4 s) is sleeping: STATUS shows it, recovery_retry ends it.
                        until(||current().is_some_and(|s|{let mut s=s.lock().unwrap();s.refresh();s.recovery.is_some_and(|h|h.retry_in_ms>1000)})).await;
                        let id=current().unwrap().lock().unwrap().instance.clone();
                        let send=|value|super::super::recovery_fixtures::request(value);
                        let info=send(serde_json::json!({"v":7,"command":"info"})).await.ok().unwrap();
                        assert_eq!(info["info"]["capabilities"]["recovery_retry"],1);
                        let status=send(serde_json::json!({"v":8,"command":"status"})).await.ok().unwrap();
                        assert_eq!(status["state"]["phase"],"recovering");assert_eq!(status["state"]["recovery"]["waiting_for_network"],false);
                        assert!(status["state"]["recovery"]["retry_in_ms"].as_u64().is_some_and(|ms|ms>0&&ms<=4000));
                        let stale=send(serde_json::json!({"v":8,"command":"recovery_retry","instance_id":"b".repeat(32)})).await.ok().unwrap();
                        assert_eq!(stale["error"],"stale_instance");
                        let response=send(serde_json::json!({"v":8,"command":"recovery_retry","instance_id":id})).await.ok().unwrap();
                        assert_eq!(response["accepted"],true,"{response}");
                    }
                }
                if matches!(case,"pause_offline"|"stop_offline"|"expiry_auth") {
                    until(||f.lock().unwrap().attempts>=2).await;
                    if case=="expiry_auth" {
                        let context=current().unwrap().lock().unwrap().recovery_context.clone().unwrap();
                        context.resume.lock().unwrap().saved.as_mut().unwrap().deadline=tokio::time::Instant::now();
                        until(||!context.resume_pending()).await;
                        let state=current().unwrap();let state=state.lock().unwrap();
                        assert!(state.playback.failed);assert!(!state.reconnecting);
                        assert!(f.lock().unwrap().transient_failures>900);
                    } else {
                        let state=current().unwrap();let state=state.lock().unwrap();
                        let (id,generation)=(state.instance.clone(),state.playback.generation);drop(state);
                        let command=if case=="pause_offline" {"pause"}else{"stop"};
                        let response=super::super::recovery_fixtures::request(serde_json::json!({"v":8,"command":command,"instance_id":id,"generation":generation})).await.ok().unwrap();
                        assert_eq!(response["accepted"],true);
                    }
                }
                if !matches!(case,"stop_offline"|"expiry_auth") {
                    until(||f.lock().unwrap().restore_calls>0).await;
                    if case=="expiry_load" {
                        let context=current().unwrap().lock().unwrap().recovery_context.clone().unwrap();
                        context.resume.lock().unwrap().saved.as_mut().unwrap().deadline=tokio::time::Instant::now();
                        until(||!context.resume_pending()).await;
                    }
                    if matches!(case,"pause_load"|"stop_load"|"logout_load") {
                        let (id,generation)={let s=current().unwrap();let s=s.lock().unwrap();(s.instance.clone(),s.playback.generation)};
                        let command=match case {"pause_load"=>"pause","stop_load"=>"stop",_=>"logout"};
                        let response=super::super::recovery_fixtures::request(serde_json::json!({"v":8,"command":command,"instance_id":id,"generation":generation})).await.ok().unwrap();
                        assert_eq!(response["accepted"],true);
                    }
                }
                let (boundary_tx,boundary_rx)=tokio::sync::oneshot::channel();
                if matches!(case,"expiry_preflight"|"expiry_publish"|"long_restore"|"unpause_expiry"|"unpause_timeout_late"|"unpause_timeout_expired") {
                    let mut fixture=f.lock().unwrap();
                    if case=="expiry_preflight" {fixture.preflight_gate=Some(boundary_rx);}
                    else if case.starts_with("unpause_") {fixture.control_gate=Some(boundary_rx);}
                    else {fixture.publication_gate=Some(boundary_rx);}
                }
                let _=gate_tx.send(());
                if matches!(case,"expiry_preflight"|"expiry_publish"|"long_restore"|"unpause_expiry"|"unpause_timeout_late"|"unpause_timeout_expired") {
                    until(||{let f=f.lock().unwrap();match case {
                        "expiry_preflight"=>f.preflight_checks>0,
                        "unpause_expiry"|"unpause_timeout_late"|"unpause_timeout_expired"=>f.control_gate.is_none(),
                        _=>f.publication_checks>0,
                    }}).await;
                    let context=current().unwrap().lock().unwrap().recovery_context.clone().unwrap();
                    {
                        let mut resume=context.resume.lock().unwrap();let saved=resume.saved.as_mut().unwrap();
                        if matches!(case,"long_restore"|"unpause_timeout_late") {saved.auto_play_until=tokio::time::Instant::now()-Duration::from_secs(1);}
                        else {saved.deadline=tokio::time::Instant::now();}
                        if case.starts_with("unpause_") {assert!(saved.play_sent);}
                    }
                    if case=="unpause_expiry" {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        assert!(context.resume_pending(),"monitor must not expire after unpause");
                    }
                }
                if case.starts_with("unpause_timeout_") {f.lock().unwrap().control_timeout=true;}
                let _=boundary_tx.send(());
                if case=="expiry_auth" {f.lock().unwrap().transient_failures=0;}
                until(||current().is_some_and(|s|{let s=s.lock().unwrap();
                    if case=="logout_load" {s.phase=="signed_out"}
                    else {s.grant_present&&!s.busy&&!s.recovery_context.as_ref().unwrap().resume_pending()}
                })).await;
                let latest=current().unwrap();
                {
                    let s=latest.lock().unwrap();
                    match case {
                        "stop_load"|"stop_offline"=>assert_eq!(s.playback.phase,"stopped"),
                        "logout_load"=>assert_eq!(s.phase,"signed_out"),
                        "metadata"|"track_unavailable"|"exhausted"|"aborted_exhausted"|"expiry_auth"|"expiry_load"|"expiry_preflight"|"expiry_publish"|"unpause_timeout_expired"=>assert!(s.playback.failed),
                        _=>{assert_eq!(s.playback.phase,if matches!(case,"paused"|"pause_load"|"pause_offline"|"long_restore"|"unpause_timeout_late"|"ended_late") {"paused"}else{"playing"},"{case}");
                            if case.starts_with("unpause_") {assert!(s.playback.position_ms>=1200);}
                            else if case.starts_with("ended") {assert_eq!(s.playback.position_ms,0);assert_eq!(queue_actor::resume_uri(&s.queue),Some(NEXT));}
                            else {assert_eq!(s.playback.position_ms,12345);}
                            assert!(s.playback.generation>7);assert!(queue_actor::resume_uri(&s.queue).is_some());},
                    }
                }
                let fixture=f.lock().unwrap();
                assert_eq!(fixture.restore_calls,match case {"stop_offline"|"expiry_auth"=>0,"exhausted"|"aborted_exhausted"=>3,"invalid"|"network"|"metadata_aborted"|"audio_key_aborted"|"audio_file_aborted"|"scratch_memory"|"offline"=>2,"invalid_many"=>5,"unpause_timeout_late"=>2,_=>1});
                if matches!(case,"metadata"|"track_unavailable") {assert_eq!(fixture.attempts,2);}
                if matches!(case,"exhausted"|"aborted_exhausted") {assert_eq!(fixture.attempts,4);}
                if case=="offline" {assert_eq!(fixture.backoff_delays,vec![1,2,4,8,16].into_iter().map(Duration::from_secs).collect::<Vec<_>>());}
                // A wake ends the 4 s backoff early and restarts the next one at the minimum (not 8 s).
                if case=="wake" {assert_eq!(fixture.backoff_delays,vec![Duration::from_secs(1);2]);}
                if case=="retry_now" {assert_eq!(fixture.backoff_delays,vec![1,2,4,1].into_iter().map(Duration::from_secs).collect::<Vec<_>>(),"{case}");}
                if case=="invalid_many" {assert!(fixture.backoff_delays==vec![1,2,4,8,16].into_iter().map(Duration::from_secs).collect::<Vec<_>>());}
                drop(fixture);
                if case=="retry_now" {
                    let id=latest.lock().unwrap().instance.clone();
                    let response=super::super::recovery_fixtures::request(serde_json::json!({"v":8,"command":"recovery_retry","instance_id":id})).await.ok().unwrap();
                    assert_eq!(response["error"],"not_recovering");assert_eq!(response["ok"],false);
                    let status=super::super::recovery_fixtures::request(serde_json::json!({"v":8,"command":"status"})).await.ok().unwrap();
                    assert!(status["state"].get("recovery").is_none());
                }
                if case=="exhausted" {
                    let response=super::super::recovery_fixtures::request(serde_json::json!({"v":8,"command":"search","query":"synthetic","offset":0})).await.ok().unwrap();
                    assert_eq!(response["accepted"],true);
                    until(||{let s=latest.lock().unwrap();!s.busy&&!s.tracks.is_empty()}).await;
                    let generation=latest.lock().unwrap().generation;
                    let response=super::super::recovery_fixtures::request(serde_json::json!({"v":8,"command":"select","generation":generation,"index":0})).await.ok().unwrap();
                    assert_eq!(response["accepted"],true);
                    until(||f.lock().unwrap().paging_selected.is_some()).await;
                    // The existing paging Select fixture intentionally waits
                    // for an explicit control; retire it before global shutdown.
                    let (id,generation)={let s=latest.lock().unwrap();(s.instance.clone(),s.playback.generation)};
                    let response=super::super::recovery_fixtures::request(serde_json::json!({"v":8,"command":"logout","instance_id":id,"generation":generation})).await.ok().unwrap();
                    assert_eq!(response["accepted"],true);
                    until(||latest.lock().unwrap().phase=="signed_out").await;
                }
            });
            tokio::select! {
                _=&mut driver=>{},
                result=&mut service=>panic!("{case}: service exited early, phase={:?}",result.err().map(|e|e.phase)),
            }
            global_tx.send_replace(true);assert!(tokio::time::timeout(Duration::from_secs(5),service).await.expect("epoch shutdown timed out").is_ok(),"{case}");
            f.lock().unwrap().epoch_states.clear();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    const NEXT:&str="spotify:track:0000000000000000000002";
    fn completed(generation:u64)->queue_actor::model::Completion {
        queue_actor::model::Completion{generation,exhausted:true,terminal:true,failed:false,sink_ack:true,helper_ack:true,samples:48_000}
    }
    // Liked Songs (or a search radio): track 1 ended from the spool inside an outage and the queue reserved its
    // natural step; the step's load has not started.
    fn ended_in_outage(tracks:u32,query:&str)->(Shared,Context,watch::Sender<bool>) {
        let(s,c,g)=fixture(false);
        {let mut st=s.lock().unwrap();
            st.tracks_mut().clear();st.query=query.into();
            for i in 1..=tracks {st.tracks_mut().push(Row{art:Default::default(),uri:format!("spotify:track:{i:022}"),title:format!("Synthetic {i}"),artist:"Synthetic".into(),duration_ms:Some(200_000+i)});}
            queue_actor::seed(&mut st,0,None,None).ok().unwrap();
            st.playback=PlaybackView{phase:"stopped",generation:7,position_ms:200_000,..Default::default()};
            assert!(queue_actor::reserve_natural(&mut st,completed(7)).is_some());assert!(st.queue.has_boundary());
        }
        (s,c,g)
    }
    fn network_failure(s:&Shared,phase:&'static str,kind:i32) {
        let failed:Result<super::super::Operation<()>>=Err(Failure::new(phase,kind));queue_actor::finish(s,&failed);
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_loss_while_waiting_for_output_preserves_the_natural_step() {
        for observed_first in [false,true] {
            let (state,context,_global)=ended_in_outage(3,"");
            let context=Arc::new(context);
            let session=librespot_core::Session::new(Default::default(),None);
            let mut player=super::super::ResidentPlayer::new_after(session.clone(),6).ok().unwrap();
            {
                let mut s=state.lock().unwrap();
                s.active_session=Some(session.clone());
                s.playback_handle=Some(player.handle());
                s.recovery_context=Some(context.clone());
            }
            // The successor was prepared, but session loss won before Load.
            let (_control,rx)=watch::channel(None);
            let mut cancel=super::super::cancellation(context.local_stop.subscribe(),rx,0,None);
            session.shutdown();
            if observed_first {assert!(context.observe_invalid(&state));}
            let result=crate::playback::select_with_lookup(
                async {Err(Failure::new("session_invalidated",1))},async {None},&mut cancel,
            ).await;
            let error=result.err().unwrap();
            assert_eq!(error.phase,if observed_first {"resident_playback"}else{"session_invalidated"});
            queue_actor::finish(&state,&Err(error));
            assert!(!player.output_failed().ok().unwrap());
            assert!(context.observe_invalid(&state));
            assert!(player.close_invalidated().await.is_ok());
            let resume=context.resume.lock().unwrap();
            let saved=resume.saved.as_ref().unwrap();
            assert_eq!(queue_actor::resume_uri(&saved.queue),Some(NEXT));
            assert_eq!(saved.view.position_ms,0);
        }
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn wifi_track_ended_in_outage_restores_the_next_track() {
        // short outage: playing from the start of track 2; past the Play window: paused at its start
        for (outage,phase) in [(Duration::from_secs(100),"playing"),(AUTO_PLAY_LIMIT+Duration::from_secs(1),"paused")] {
            let(s,mut c,_g)=ended_in_outage(3,"");c.fixture=Some(Arc::new(Mutex::new(Fixture::default())));
            network_failure(&s,"audio_key",14);assert!(s.lock().unwrap().playback.failed,"the step's load failed on the network");
            tokio::time::advance(outage).await;
            assert!(c.observe_invalid(&s));
            {let mut resume=c.resume.lock().unwrap();let saved=resume.saved.as_mut().unwrap();
                assert_eq!(queue_actor::resume_uri(&saved.queue),Some(NEXT));
                assert_eq!((saved.view.position_ms,saved.view.generation,saved.view.duration_ms),(0,7,Some(200_002)));
                assert_eq!(restore_position(saved.view),0);assert_eq!(saved.ready_phase(),phase);
                let mut queue=saved.queue.clone();queue_actor::restored(&mut queue,8).ok().unwrap();}
            // the fixture restore publishes the paused replacement at the start of track 2
            assert!(c.resume_attempt());
            let view=c.fixture_restore(&s).await.ok().unwrap().unwrap();assert_eq!((view.phase,view.position_ms,view.generation),("paused",0,8));
            // the ten-minute bound runs from the track end
            tokio::time::advance(RESUME_LIMIT-outage).await;c.expire_resume(&mut s.lock().unwrap());
            assert!(!c.resume_pending());assert!(s.lock().unwrap().playback.failed,"expiry surfaces failure, never idle");
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_track_end_boundary_is_dropped_by_user_intent_and_non_network_failures() {
        for drop in ["track_unavailable","queue_context","cancel","disarm","stop","select"] {
            let(s,c,_g)=ended_in_outage(3,"");
            match drop {
                "track_unavailable"=>network_failure(&s,"track_unavailable",14),
                "queue_context"=>network_failure(&s,"queue_context",9),
                "cancel"=>network_failure(&s,"resident_playback",1),
                "disarm"=>s.lock().unwrap().queue.disarm(),
                "stop"=>c.request_stop(),
                _=>s.lock().unwrap().queue.select_admitted(),
            }
            assert!(c.observe_invalid(&s),"{drop}");assert!(!c.resume_pending(),"{drop}: no restore");
            // an accepted Select surfaces as failed playback; the others leave nothing to surface
            assert_eq!(c.resume.lock().unwrap().failed.is_some(),drop=="select","{drop}");
        }
        // a completed step (or the end of the context) leaves nothing behind
        let(s,c,_g)=ended_in_outage(3,"");
        let done:Result<super::super::Operation<()>>=Ok(super::super::Operation::Complete(()));queue_actor::finish(&s,&done);
        assert!(!s.lock().unwrap().queue.has_boundary());assert!(c.observe_invalid(&s));assert!(!c.resume_pending());
        let(s,_c,_g)=fixture(false);
        {let mut st=s.lock().unwrap();st.playback.phase="stopped";assert!(queue_actor::reserve_natural(&mut st,completed(7)).is_none());assert!(!st.queue.has_boundary());}
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_track_end_needing_a_provider_page_surfaces_failed_not_idle() {
        // a search radio has no cached next track: it cannot continue offline
        let(s,c,_g)=ended_in_outage(1,"synthetic");
        network_failure(&s,"queue_radio",14);
        assert!(c.observe_invalid(&s));assert!(!c.resume_pending());
        let resume=c.resume.lock().unwrap();assert!(resume.canceled);
        let failed=resume.failed.unwrap();assert!(failed.failed);assert_eq!((failed.phase,failed.generation),("failed",7));
    }
    fn current_resume_pending(f:&Arc<Mutex<Fixture>>)->bool {
        let state=f.lock().unwrap().epoch_states.last().unwrap().clone();
        let state=state.lock().unwrap();state.recovery_context.as_ref().unwrap().resume_pending()
    }

}
#[cfg(test)]
mod boot_recovery_tests {
    use super::*;
    use tokio::time::Instant;
    fn context(f:&Arc<Mutex<Fixture>>,delay:u64)->(Arc<Context>,watch::Sender<bool>) {
        let (global_tx,global)=watch::channel(false);let(local,_)=watch::channel(false);
        (Arc::new(Context::new(None,Duration::from_secs(delay),Some(f.clone()),global,local)),global_tx)
    }
    fn fixture(network:Option<bool>)->Arc<Mutex<Fixture>> {Arc::new(Mutex::new(Fixture{network,..Default::default()}))}
    #[tokio::test(start_paused = true)]
    async fn first_probe_offsets_only_the_first_recheck() {
        let f = fixture(Some(true));
        f.lock().unwrap().first_probe = Some(Duration::from_millis(245));
        let (c, _global) = context(&f, 30);
        let mut cancel: crate::Cancellation = Box::pin(std::future::pending());
        let start = Instant::now();
        assert!(c.wait_ready(&mut cancel).await.is_ok());
        assert_eq!(start.elapsed(), Duration::ZERO);

        f.lock().unwrap().network = Some(false);
        let wait = c.wait_ready(&mut cancel);
        tokio::pin!(wait);
        for (elapsed, remaining) in [(45, 200), (245, 955), (1000, 955)] {
            tokio::select! { biased;
                _ = &mut wait => panic!("left wait without a route"),
                _ = tokio::time::sleep(Duration::from_millis(elapsed)) => {}
            }
            assert_eq!(c.hint().retry_in_ms, remaining);
        }
        f.lock().unwrap().network = Some(true);
        assert!(c.retry_now());
        assert!(wait.await.is_ok());
        assert_eq!(start.elapsed(), Duration::from_millis(1290));
    }

    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn boot_auth_waits_in_place_for_a_usable_route_and_clock() {
        let f = fixture(Some(false));
        f.lock().unwrap().clock_untrusted = true;
        let (c, _global) = context(&f, 30);
        let original = fixture_payload();
        let mut cancel: crate::Cancellation = Box::pin(std::future::pending());
        let start = Instant::now();
        let auth = c.authenticate(&original, &mut cancel);
        tokio::pin!(auth);
        for reason in [RecoveryReason::NoNetwork, RecoveryReason::Clock] {
            tokio::select! {
                _ = &mut auth => panic!("left the current epoch while waiting for prerequisites"),
                _ = tokio::time::sleep(Duration::from_millis(15250)) => {}
            }
            let hint = c.detailed_hint();
            assert_eq!(hint.reason, Some(reason));
            assert_eq!(hint.waiting_for_network, reason == RecoveryReason::NoNetwork);
            assert_eq!(hint.attempts, Some(0));
            assert!((1..=1000).contains(&hint.retry_in_ms));
            assert_eq!(f.lock().unwrap().attempts, 0);
            assert_eq!(f.lock().unwrap().sessions, 0);
            assert!(!original.credentials.auth_data.is_empty());
            f.lock().unwrap().network = Some(true);
        }
        f.lock().unwrap().clock_untrusted = false;
        let auth = auth.await.ok().unwrap();
        assert_eq!(start.elapsed(), Duration::from_millis(31025));
        assert_eq!(auth.payload.device_id, original.device_id);
        assert_eq!(f.lock().unwrap().attempts, 1);
        assert_eq!(f.lock().unwrap().sessions, 1);
        assert!(!c.retry_now());
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn boot_prerequisite_wait_obeys_logout_shutdown_cancel_and_retry() {
        for action in ["logout", "shutdown", "cancel", "retry"] {
            let f = fixture(Some(false));
            let (c, global) = context(&f, 30);
            let original = fixture_payload();
            let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
            let mut cancel: crate::Cancellation = Box::pin(async move { let _ = cancel_rx.await; Ok(()) });
            let auth = c.authenticate(&original, &mut cancel);
            tokio::pin!(auth);
            tokio::select! {
                _ = &mut auth => panic!("did not wait"),
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
            match action {
                "logout" => assert!(c.request_logout()),
                "shutdown" => { global.send_replace(true); }
                "cancel" => cancel_tx.send(()).unwrap(),
                _ => {
                    f.lock().unwrap().network = Some(true);
                    assert!(c.retry_now());
                }
            }
            let result = tokio::time::timeout(Duration::from_millis(100), auth).await.expect("slow wake");
            if action == "retry" {
                assert!(result.is_ok());
            } else {
                assert!(matches!(result, Err(e) if e.kind == 1));
                assert_eq!(f.lock().unwrap().attempts, 0);
            }
            assert!(!c.retry_now());
        }
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn boot_clock_step_during_retry_after_preserves_the_scheduled_spread() {
        let f=fixture(Some(true));f.lock().unwrap().clock_untrusted=true;
        let(c,_global)=context(&f,30);let mut c=Arc::try_unwrap(c).ok().unwrap();
        c.min_delay=Duration::from_secs(10);let c=Arc::new(c);
        let mut cancel:crate::Cancellation=Box::pin(std::future::pending());
        assert_eq!(c.detailed_hint().reason,Some(RecoveryReason::Clock));
        let start=Instant::now();
        let wait=tokio::spawn({let c=c.clone();async move{c.backoff().await.is_ok()}});
        tokio::time::sleep(Duration::from_millis(2500)).await;
        {let mut f=f.lock().unwrap();f.clock_untrusted=false;f.clock_step_ms=208_000_000_000;}
        tokio::time::sleep(Duration::from_secs(7)).await;
        assert!(!wait.is_finished(),"NTP cannot bypass the provider floor");
        assert!(wait.await.unwrap());
        // The NTP step was during a provider wait. It must not erase the
        // scheduled spread or reset the next retry ceiling.
        assert_eq!(start.elapsed(),Duration::from_secs(30));
        assert!(!c.expedited());
        assert!(c.authenticate(&fixture_payload(),&mut cancel).await.is_ok());
        assert_eq!(f.lock().unwrap().attempts,1);
        c.mark_authenticated();assert_eq!(c.detailed_hint().attempts,Some(0));
        assert_eq!(c.reason(),RecoveryReason::Unknown);
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn signed_in_wifi_drop_uses_operstate_with_debounce_and_no_idle_timer() {
        let f=fixture(None);
        {let mut f=f.lock().unwrap();
            f.route_table=Some("Iface Destination Gateway Flags RefCnt Use Metric Mask\nwlan0 00000000 0100A8C0 0003 0 0 0 00000000\n".into());
            f.operstate=Some("dormant\n".into());}
        let (c,_global)=context(&f,30);
        let state=Arc::new(Mutex::new(State::new("a".repeat(32),1)));
        c.observe_network(&state);
        assert!(c.intent.lock().unwrap().network_down_since.is_none());
        let session=memory_session(config(None).ok().unwrap()).ok().unwrap();
        state.lock().unwrap().active_session=Some(session.0.clone());
        c.observe_network(&state);
        tokio::time::advance(Duration::from_secs(2)).await;c.observe_network(&state);
        assert!(!session.0.is_invalid());
        f.lock().unwrap().operstate=Some("up\n".into());c.observe_network(&state);
        f.lock().unwrap().operstate=Some("dormant\n".into());c.observe_network(&state);
        tokio::time::advance(Duration::from_secs(2)).await;c.observe_network(&state);
        assert!(!session.0.is_invalid());
        tokio::time::advance(Duration::from_secs(1)).await;c.observe_network(&state);
        assert!(session.0.is_invalid());assert!(c.observe_invalid(&state));
        assert!(c.invalidating());
    }

    // Measured on the DISC: a 150 s wpa_cli disconnect kept the default route and carrier=1; operstate went
    // up -> dormant -> up about a second after reassociation.
    #[test]
    fn boot_network_needs_the_default_route_interface_operationally_up() {
        let table="Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
            wlan0\t00000000\t0100A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";
        for (state,want) in [(Some("up\n"),true),(Some("unknown\n"),true),(None,true),(Some("dormant\n"),false),(Some("down\n"),false),
            (Some("lowerlayerdown\n"),false),(Some("notpresent\n"),false),(Some("testing\n"),false)] {
            let mut asked=Vec::new();
            assert_eq!(network_usable(table,|iface|{asked.push(iface.to_owned());state.map(str::to_owned)}),want,"{state:?}");
            assert_eq!(asked,["wlan0"],"only the default route's interface is read");
        }
        // no default route (cold boot before DHCP): operstate is never read
        assert!(!network_usable(&table.replace("\t00000000\t0100A8C0","\t0000A8C0\t00000000"),|_|panic!("read without a route")));
        // any usable default route will do; a hostile interface name never becomes a path
        let two=format!("{table}eth0\t00000000\t0101A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0\n");
        assert!(network_usable(&two,|iface|Some(if iface=="eth0" {"up"}else{"dormant"}.into())));
        assert!(!network_usable(&table.replace("wlan0",".."),|_|Some("up".into())));
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn boot_backoff_wakes_when_a_dormant_interface_reassociates() {
        let table="Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
            wlan0\t00000000\t0100A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";
        let f=Arc::new(Mutex::new(Fixture{route_table:Some(table.into()),operstate:Some("dormant\n".into()),..Default::default()}));
        let(c,_g)=context(&f,30);let start=Instant::now();
        let task=tokio::spawn({let c=c.clone();async move{c.backoff().await.is_ok()}});
        tokio::time::sleep(Duration::from_millis(5500)).await;
        assert!(!task.is_finished(),"the route alone is not a usable network");
        assert!(c.hint().waiting_for_network,"STATUS says so while dormant");
        f.lock().unwrap().operstate=Some("up\n".into());
        assert!(task.await.unwrap());assert_eq!(start.elapsed(),Duration::from_secs(6));
        assert!(c.expedited());assert!(!c.hint().waiting_for_network);
    }
    #[test]
    fn boot_default_route_requires_an_up_zero_destination_and_mask() {
        let head="Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n";
        let subnet="wlan0\t0000A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n";
        let default="wlan0\t00000000\t0100A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";
        for (rows,want) in [(String::new(),false),(subnet.into(),false),(format!("{subnet}{default}"),true),
            ("\n \t\n".into(),false),(format!("\n \t\n{default}"),true),
            (default.replace("\t0003\t","\t0002\t"),false),
            ("wlan0\t00000000\t0100A8C0\t0003\t0\t0\t0\t000000FF\t0\t0\t0\n".into(),false),
            (default.replace("\t0003\t","\tzz\t"),false),("wlan0\t00000000\t0100A8C0\n".into(),false)] {
            assert_eq!(default_routes(&format!("{head}{rows}")).next().is_some(),want,"{rows}");
        }
        // The first line is the header, never a route.
        assert!(default_routes(default).next().is_none());
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn boot_backoff_wakes_when_a_default_route_appears() {
        let f=fixture(Some(false));let(c,_g)=context(&f,30);let start=Instant::now();
        let task=tokio::spawn({let c=c.clone();async move{c.backoff().await.is_ok()}});
        tokio::time::sleep(Duration::from_millis(3500)).await;
        assert!(!task.is_finished());
        assert_eq!(c.hint(),Hint{reason:None,attempts:None,retry_after_ms:None,waiting_for_network:true,retry_in_ms:26500});
        f.lock().unwrap().network=Some(true);
        assert!(task.await.unwrap());
        // the next one-second sample, not the 30 s delay
        assert_eq!(start.elapsed(),Duration::from_secs(4));
        assert!(c.expedited());assert_eq!(c.hint(),Hint{reason:None,attempts:None,retry_after_ms:None,waiting_for_network:false,retry_in_ms:0});
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn boot_backoff_sleeps_the_full_delay_without_a_change() {
        for network in [Some(false),None] {
            let f=fixture(network);let(c,_g)=context(&f,8);let start=Instant::now();
            assert!(c.backoff().await.is_ok());
            assert_eq!(start.elapsed(),Duration::from_secs(8));assert!(!c.expedited());
            assert_eq!(c.hint().waiting_for_network,network==Some(false));
            // a change below the step threshold is ordinary drift
            let(c,_g)=context(&f,8);f.lock().unwrap().clock_step_ms=29_000;
            let start=Instant::now();assert!(c.backoff().await.is_ok());
            assert_eq!(start.elapsed(),Duration::from_secs(8));assert!(!c.expedited());
        }
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn boot_route_or_clock_change_during_an_attempt_wakes_the_next_backoff() {
        let f=fixture(Some(false));let(first,_g)=context(&f,2);
        assert!(first.backoff().await.is_ok());assert!(!first.expedited());
        // The route appears while an attempt runs (no backoff sleeping): the next epoch's first sample wakes.
        f.lock().unwrap().network=Some(true);
        let(next,_g)=context(&f,16);next.inherit(first.observed());let start=Instant::now();
        assert!(next.backoff().await.is_ok());assert_eq!(start.elapsed(),Duration::ZERO);assert!(next.expedited());
        // once seen up, it does not wake again
        let(again,_g)=context(&f,4);again.inherit(next.observed());let start=Instant::now();
        assert!(again.backoff().await.is_ok());assert_eq!(start.elapsed(),Duration::from_secs(4));assert!(!again.expedited());
        // NTP steps a Mar 2020 boot clock during an attempt: one wake, then the new baseline holds
        f.lock().unwrap().clock_step_ms=208_000_000_000;
        let(step,_g)=context(&f,8);step.inherit(again.observed());let start=Instant::now();
        assert!(step.backoff().await.is_ok());assert_eq!(start.elapsed(),Duration::ZERO);assert!(step.expedited());
        let(after,_g)=context(&f,8);after.inherit(step.observed());let start=Instant::now();
        assert!(after.backoff().await.is_ok());assert_eq!(start.elapsed(),Duration::from_secs(8));assert!(!after.expedited());
        // a step (either direction) while the backoff sleeps
        let(live,_g)=context(&f,30);live.inherit(after.observed());let start=Instant::now();
        let task=tokio::spawn({let c=live.clone();async move{c.backoff().await.is_ok()}});
        tokio::time::sleep(Duration::from_millis(2500)).await;f.lock().unwrap().clock_step_ms=0;
        assert!(task.await.unwrap());assert_eq!(start.elapsed(),Duration::from_secs(3));assert!(live.expedited());
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn boot_recovery_retry_only_interrupts_a_waiting_backoff() {
        let f=fixture(None);let(c,_g)=context(&f,30);
        assert!(!c.retry_now(),"nothing is waiting");
        // a refused retry leaves no permit behind: a later backoff still sleeps
        let(idle,_g)=context(&f,2);assert!(!idle.retry_now());let start=Instant::now();
        assert!(idle.backoff().await.is_ok());assert_eq!(start.elapsed(),Duration::from_secs(2));assert!(!idle.expedited());
        let start=Instant::now();
        let task=tokio::spawn({let c=c.clone();async move{c.backoff().await.is_ok()}});
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(c.hint().retry_in_ms>29_000);assert!(c.retry_now());
        assert!(task.await.unwrap());assert_eq!(start.elapsed(),Duration::from_millis(10));assert!(c.expedited());
        assert!(!c.retry_now(),"the attempt is running");
        // Logout and shutdown still end a backoff as interruptions, never as a retry
        let(out,_g)=context(&f,30);out.request_logout();assert!(out.backoff().await.is_err());assert!(!out.expedited());
        let(stopping,global)=context(&f,30);global.send_replace(true);assert!(stopping.backoff().await.is_err());
    }
}

#[cfg(test)]
mod resilience_backoff_tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn shared_route_or_clock_recovery_spreads_local_wakes() {
        use rand::{SeedableRng, rngs::StdRng};
        let mut rng = StdRng::seed_from_u64(20261213);
        let mut peaks = Vec::new();
        // Replay each device against the same paused timeline. The route or
        // clock changes 5.25 s after boot. No provider calls or credentials.
        for backoff in [false, true] {
            let mut counts = [0usize; 10];
            for id in 0..5000 {
                let clock = id % 2 == 0;
                let f = Arc::new(Mutex::new(Fixture {
                    network: Some(clock),
                    clock_untrusted: clock,
                    first_probe: Some(first_probe_delay(&mut rng)),
                    ..Default::default()
                }));
                let (_global, stop) = watch::channel(false);
                let (local, _) = watch::channel(false);
                let c = Context::new(None, Duration::from_secs(30), Some(f.clone()), stop, local);
                let mut cancel: crate::Cancellation = Box::pin(std::future::pending());
                let wait = async {
                    if backoff { c.backoff().await } else { c.wait_ready(&mut cancel).await }
                };
                tokio::pin!(wait);
                tokio::select! { biased;
                    _ = &mut wait => panic!("advanced before local readiness"),
                    _ = tokio::time::sleep(Duration::from_millis(5250)) => {}
                }
                {
                    let mut f = f.lock().unwrap();
                    f.network = Some(true);
                    f.clock_untrusted = false;
                    if clock { f.clock_step_ms = 208_000_000_000; }
                }
                let released = tokio::time::Instant::now();
                assert!(wait.await.is_ok());
                let ms = released.elapsed().as_millis() as usize;
                assert!((1..=1000).contains(&ms), "waited {ms} ms");
                assert!(c.expedited());
                assert!(!c.retry_now());
                counts[(ms - 1) / 100] += 1;
            }
            println!("5000 simultaneous local recoveries, backoff={backoff}, wakes per 100 ms: {counts:?}");
            peaks.push(*counts.iter().max().unwrap());
        }
        assert!(peaks.iter().all(|peak| *peak < 650), "peaks {peaks:?}");
    }


    #[test]
    fn shared_throttle_preserves_the_spread_across_five_thousand_devices() {
        use rand::{Rng, SeedableRng, rngs::StdRng};
        let mut rng = StdRng::seed_from_u64(20261212);
        for ceiling_ms in [1000, 30000] {
            let floor = Duration::from_secs(30);
            let mut counts = std::collections::HashMap::new();
            for _ in 0..5000 {
                let jitter = Duration::from_millis(rng.random_range(0..=ceiling_ms));
                let delay = scheduled_delay(floor, jitter);
                assert!(delay >= floor && delay <= Duration::from_secs(60));
                assert_eq!(scheduled_delay(Duration::ZERO, jitter), jitter);
                *counts.entry(delay.as_millis() / 100).or_insert(0usize) += 1;
            }
            let peak = counts.values().max().copied().unwrap();
            println!("5000 simulated devices, jitter ceiling {ceiling_ms} ms, peak per 100 ms: {peak}");
            assert!(peak < if ceiling_ms == 1000 { 650 } else { 50 });
        }
    }

    #[tokio::test(start_paused = true)]
    async fn reconnect_during_a_shared_throttle_preserves_spread_and_logout() {
        // The 30 s tick first sees a route that returned halfway through
        // the preceding interval. Only an observed post-floor outage can
        // safely justify waking early.
        for (return_ms, logout) in [(2000, true), (2000, false), (29500, false), (30500, false)] {
            let (_global, stop) = watch::channel(false);
            let (local, _) = watch::channel(false);
            let f = Arc::new(Mutex::new(Fixture { network: Some(false), ..Default::default() }));
            let floor = Duration::from_secs(30);
            let delay = scheduled_delay(floor, Duration::from_secs(30));
            let mut c = Context::new(None, delay, Some(f.clone()), stop, local);
            c.min_delay = floor;
            let c = Arc::new(c);
            let start = tokio::time::Instant::now();
            let task = tokio::spawn({
                let c = c.clone();
                async move { (c.backoff().await.is_ok(), start.elapsed()) }
            });
            tokio::task::yield_now().await;
            assert_eq!(c.hint().retry_in_ms, 60_000);
            tokio::time::sleep(Duration::from_millis(return_ms)).await;
            f.lock().unwrap().network = Some(true);
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert!(!c.hint().waiting_for_network);
            if logout {
                c.request_logout();
                assert_eq!(task.await.unwrap(), (false, Duration::from_secs(4)));
            } else if return_ms > 30000 {
                assert_eq!(task.await.unwrap(), (true, Duration::from_secs(31)));
                assert!(c.expedited());
            } else {
                assert_eq!(task.await.unwrap(), (true, delay));
                assert!(!c.expedited());
            }
        }
    }

    #[test]
    fn full_jitter_stays_within_a_growing_capped_ceiling() {
        let mut previous=Duration::ZERO;
        for expected in [1,2,4,8,16,30,30] {
            let(ceiling,delay)=next_delay(previous);assert_eq!(ceiling,Duration::from_secs(expected));assert!(delay<=ceiling);previous=ceiling;
        }
        let samples:std::collections::HashSet<_>=(0..64).map(|_|next_delay(Duration::from_secs(30)).1).collect();assert!(samples.len()>1);
    }
    #[tokio::test(start_paused=true)]
    async fn backoff_resets_only_after_sixty_healthy_seconds() {
        let(_tx,stop)=watch::channel(false);let(local,_)=watch::channel(false);
        let c=Context::new(None,Duration::ZERO,None,stop,local);c.mark_authenticated();
        tokio::time::advance(Duration::from_secs(59)).await;assert!(!c.authenticated());
        tokio::time::advance(Duration::from_secs(1)).await;assert!(c.authenticated());
        c.retry_after(Duration::from_secs(999));assert_eq!(c.retry_floor(),Duration::from_secs(30));
        let(_tx,stop)=watch::channel(false);let(local,_)=watch::channel(false);
        let c=Context::new(None,Duration::ZERO,None,stop,local);c.mark_authenticated();
        tokio::time::advance(Duration::from_secs(59)).await;
        let mut state=State::new("a".repeat(32),1);
        let session=librespot_core::Session::new(librespot_core::config::SessionConfig::default(),None);session.shutdown();state.active_session=Some(session);
        assert!(c.observe_invalid(&Arc::new(Mutex::new(state))));
        tokio::time::advance(Duration::from_secs(15)).await;assert!(!c.authenticated());
    }
    #[tokio::test(start_paused=true)]
    async fn retry_after_minimum_survives_an_early_user_wake() {
        let(_tx,stop)=watch::channel(false);let(local,_)=watch::channel(false);
        let fixture=Arc::new(Mutex::new(Fixture::default()));
        let mut c=Context::new(None,Duration::from_secs(30),Some(fixture),stop,local);c.min_delay=Duration::from_secs(10);
        let start=tokio::time::Instant::now();let wait=c.backoff();tokio::pin!(wait);
        tokio::select!{_=&mut wait=>panic!("backoff returned early"),_=tokio::time::sleep(Duration::from_millis(1))=>{}}
        assert!(c.retry_now());
        tokio::select!{_=&mut wait=>panic!("Retry-After was bypassed"),_=tokio::time::sleep(Duration::from_secs(9))=>{}}
        assert!(c.hint().retry_in_ms <= 1000);
        assert!(wait.await.is_ok());assert_eq!(start.elapsed(),Duration::from_secs(10));
    }

    #[tokio::test]
    async fn re_pairing_discards_failed_playback_from_the_refused_session() {
        let(_tx,stop)=watch::channel(false);let(local,_)=watch::channel(false);
        let c=Context::new(None,Duration::ZERO,None,stop,local);
        c.resume.lock().unwrap().failed=Some(super::super::PlaybackView{phase:"failed",failed:true,..Default::default()});
        c.explicit_authorize();let resume=c.resume.lock().unwrap();
        assert!(resume.canceled && resume.failed.is_none() && resume.saved.is_none());
    }

}
