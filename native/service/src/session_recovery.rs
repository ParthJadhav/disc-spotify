//! Private native epoch handoff. No credentials are serialized by this module.
use super::{Authenticated, Failure, Payload, Result, Shared, State, Vault, WorkKind, config, fixture_payload, memory_session};
use std::{sync::{Arc, Mutex}, time::Duration};
use tokio::sync::watch;

pub(super) struct Held {
    pub vault: Vault,
    pub payload: Payload,
}
#[derive(Default)]
struct Intent {
    positive_invalid: bool,
    logout: bool,
    stop: bool,
    retry: bool,
    held: Option<Held>,
}
#[derive(Default)]
pub(super) struct Fixture {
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
    pub sessions: u32,
    pub joins: u32,
    pub joined_samples: Option<u64>,
    pub active: Option<librespot_core::Session>,
    pub backoffs: u32,
    pub helper_path: Option<std::path::PathBuf>,
    pub start_pcm: bool,
    pub pcm_completed: Option<tokio::sync::oneshot::Receiver<()>>,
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
pub(super) struct Resume {
    pub queue: super::queue_actor::QueueState,
    pub view: super::PlaybackView,
    pub attempts: u8,
}
#[derive(Default)]
pub(super) struct ResumeState {pub saved:Option<Resume>,pub canceled:bool}
pub(super) struct Context {
    pub resume: Arc<Mutex<ResumeState>>,
    intent: Mutex<Intent>,
    pub global_stop: watch::Receiver<bool>,
    pub local_stop: watch::Sender<bool>,
    wake: watch::Sender<u64>,
    pub delay: Duration,
    pub fixture: Option<Arc<Mutex<Fixture>>>,
    pub continuation: bool,
}
impl Context {
    pub fn new(held: Option<Held>, delay: Duration, fixture: Option<Arc<Mutex<Fixture>>>, global_stop: watch::Receiver<bool>, local_stop: watch::Sender<bool>) -> Self {
        let continuation = held.is_some();
        let (wake, _) = watch::channel(0);
        Self { resume:Arc::new(Mutex::new(ResumeState::default())), intent: Mutex::new(Intent { held, ..Default::default() }), global_stop, local_stop, wake, delay, fixture, continuation }
    }
    pub fn invalidating(&self) -> bool { self.intent.lock().unwrap_or_else(|e|e.into_inner()).positive_invalid }
    pub fn logout(&self) -> bool { self.intent.lock().unwrap_or_else(|e|e.into_inner()).logout }
    pub fn request_logout(&self) -> bool {
        let mut i=self.intent.lock().unwrap_or_else(|e|e.into_inner());
        let fresh=!i.logout; i.logout=true; drop(i);self.request_stop();
        self.wake.send_modify(|v|*v=v.saturating_add(1)); fresh
    }
    pub fn request_stop(&self) {
        self.intent.lock().unwrap_or_else(|e|e.into_inner()).stop=true;
        let mut resume=self.resume.lock().unwrap_or_else(|e|e.into_inner());resume.saved=None;resume.canceled=true;
    }
    pub fn resume_pending(&self)->bool {self.resume.lock().unwrap_or_else(|e|e.into_inner()).saved.is_some()}
    pub fn resume_attempt(&self)->bool {
        let mut resume=self.resume.lock().unwrap_or_else(|e|e.into_inner());
        if let Some(saved)=&mut resume.saved {if saved.attempts>=3 {return false;}saved.attempts+=1;}
        true
    }
    pub fn resume_exhausted(&self)->bool {
        self.resume.lock().unwrap_or_else(|e|e.into_inner()).saved.as_ref().is_some_and(|s|s.attempts>=3)
    }
    pub fn fixture_logout_cutover(&self) {
        if let Some(fixture)=&self.fixture {
            let fixture=fixture.lock().unwrap_or_else(|e|e.into_inner());
            if fixture.invalidate_on_logout {
                if let Some(session)=&fixture.active {session.shutdown();}
            }
            if fixture.signal_on_logout {unsafe{libc::kill(libc::getpid(),libc::SIGTERM);}}
        }
    }
    pub fn fixture_shutdown_fenced(&self) {
        if let Some(f)=&self.fixture {f.lock().unwrap_or_else(|e|e.into_inner()).shutdown_fenced=true;}
    }
    pub async fn fixture_shutdown_hold(&self) {
        if self.fixture.as_ref().is_some_and(|f|{let f=f.lock().unwrap_or_else(|e|e.into_inner());f.hold_shutdown&&f.shutdown_fenced}) {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
    pub fn fixture_fs(&self, started: bool) {
        if let Some(f)=&self.fixture {
            let mut f=f.lock().unwrap_or_else(|e|e.into_inner());
            if started {f.fs_started=true;}else{f.fs_finished=true;}
            drop(f);self.wake.send_modify(|v|*v=v.saturating_add(1));
        }
    }
    pub async fn fixture_accept_error(&self) {
        let mut wake=self.wake.subscribe();
        loop {
            if self.fixture.as_ref().is_some_and(|f|{let f=f.lock().unwrap_or_else(|e|e.into_inner());f.accept_error&&f.fs_started&&!f.fs_finished}) {return;}
            if wake.changed().await.is_err(){std::future::pending::<()>().await;}
        }
    }
    pub fn take_held(&self) -> Option<Held> { self.intent.lock().unwrap_or_else(|e|e.into_inner()).held.take() }
    pub fn handoff(&self, held: Held) { self.intent.lock().unwrap_or_else(|e|e.into_inner()).held=Some(held); }
    pub fn retry(&self) -> bool { self.intent.lock().unwrap_or_else(|e|e.into_inner()).retry }
    pub fn mark_retry(&self) { self.intent.lock().unwrap_or_else(|e|e.into_inner()).retry=true; }
    pub fn reset_after_logout(&self) {
        *self.intent.lock().unwrap_or_else(|e|e.into_inner())=Intent::default();
        if !*self.global_stop.borrow() { self.local_stop.send_replace(false); }
    }
    pub fn explicit_authorize(&self) { self.intent.lock().unwrap_or_else(|e|e.into_inner()).logout=false; }
    pub fn observe_invalid(&self, state: &Shared) -> bool {
        let mut s=state.lock().unwrap_or_else(|e|e.into_inner());
        if s.mutations_closed {return false;}
        if self.invalidating() {return true;}
        if !s.active_session.as_ref().is_some_and(|session|session.is_invalid()) {return false;}
        // The same lock fences accepted commands. Intentional cleanup takes the
        // active marker under this lock before it shuts down/drops a Session.
        self.intent.lock().unwrap_or_else(|e|e.into_inner()).positive_invalid=true;
        {
            let mut resume=self.resume.lock().unwrap_or_else(|e|e.into_inner());
            if resume.saved.is_none() && !resume.canceled {
                let view=s.playback_handle.as_ref().and_then(|h|h.snapshot().ok())
                    .filter(|v|matches!(v.phase,"playing"|"paused")&&!v.failed)
                    .or_else(||if s.playback.failed {s.last_active.filter(|v|v.generation==s.playback.generation)}else{Some(s.playback)});
                if let Some(view)=view {
                    if super::queue_actor::resumable(&s,view).is_some() {
                        resume.saved=Some(Resume{queue:s.queue.clone(),view,attempts:0});
                    }
                }
            }
        }
        s.active_session=None;recovering(&mut s);self.local_stop.send_replace(true);true
    }
    pub async fn interrupted(&self) {
        let mut global=self.global_stop.clone(); let mut wake=self.wake.subscribe();
        loop {
            if *global.borrow() || self.logout() { return; }
            tokio::select! { result=global.changed()=>if result.is_err(){return;}, result=wake.changed()=>if result.is_err(){return;} }
        }
    }
    pub async fn backoff(&self) -> Result<()> {
        if let Some(f)=&self.fixture { f.lock().unwrap_or_else(|e|e.into_inner()).backoffs+=1; }
        tokio::select! { biased;
            _=self.interrupted()=>Err(Failure::new("session_recovery",1)),
            _=tokio::time::sleep(self.delay)=>Ok(()),
        }
    }
    pub async fn authenticate(&self, original: &Payload, cancel: &mut crate::Cancellation) -> Result<Authenticated> {
        // The bound lives at the shared authentication entry point so an AP
        // loss during restore cannot admit a fourth session attempt.
        if !self.resume_attempt() {return Err(Failure::new("session_recovery",9));}
        // Never move the only reusable credential out of retained original Payload.
        let credentials=crate::persistence::OwnedCredentials::new(original.credentials.clone());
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
            tokio::select! {biased; _=self.interrupted()=>Err(Failure::new("session_recovery",1)), result=crate::bounded("enrollment_auth",75,operation,cancel)=>result}
        } else {
            tokio::select! {biased;
                _=self.interrupted()=>Err(Failure::new("session_recovery",1)),
                result=super::authenticate(credentials,config(Some(&original.device_id))?,"session_recovery",cancel)=>result,
            }
        }
    }
}
pub(super) fn recovering(s: &mut State) {
    s.clear(); s.grant_present=false; s.enrollment_allowed=false;
    s.private=None; s.authorization.id=0; s.authorization.phase="idle";
    s.authorization.phone_url.clear();s.authorization.remaining_ms=0;s.authorization.cancelable=false;
    s.phase="recovering";s.error=None;s.busy=true;s.work=WorkKind::Recovery;
}
pub(super) fn retryable(error: &Failure) -> bool {
    error.saved_auth_retry && matches!(error.kind,4|14) && matches!(error.phase,"client_token"|"access_point"|"login5"|"enrollment_auth")
}
pub(super) fn next_delay(previous: Duration) -> Duration {
    if previous.is_zero() {Duration::from_secs(1)}else{previous.saturating_mul(2).min(Duration::from_secs(30))}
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
        s.tracks.push(Row{art:Default::default(),uri:"spotify:track:0000000000000000000001".into(),title:"Synthetic".into(),artist:"Synthetic".into(),duration_ms:Some(30000)});
        queue_actor::seed(&mut s,0,None,None).ok().unwrap();
        let session=librespot_core::Session::new(librespot_core::config::SessionConfig::default(),None);
        session.shutdown();s.active_session=Some(session);
        (Arc::new(Mutex::new(s)),c,global_tx)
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
    #[tokio::test(flavor="current_thread")]
    async fn wifi_transient_authentication_gives_up_after_three_attempts() {
        let(s,mut c,_global)=fixture(false);let f=Arc::new(Mutex::new(Fixture{transient_failures:10,..Default::default()}));
        c.fixture=Some(f.clone());assert!(c.observe_invalid(&s));
        for attempt in 1..=3 {
            let mut cancel:crate::Cancellation=Box::pin(std::future::pending());
            assert!(c.authenticate(&fixture_payload(),&mut cancel).await.is_err());
            assert_eq!(c.resume_exhausted(),attempt==3);
        }
        let mut cancel:crate::Cancellation=Box::pin(std::future::pending());
        assert!(c.authenticate(&fixture_payload(),&mut cancel).await.is_err());
        assert_eq!(f.lock().unwrap().attempts,3);
        c.request_stop();let mut s=s.lock().unwrap();s.playback_failed();
        assert!(s.playback.failed);assert_eq!(s.playback.phase,"failed");assert!(!c.resume_pending());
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
        let(s,c,_global)=fixture(false);assert!(c.observe_invalid(&s));let c=Arc::new(c);
        s.lock().unwrap().recovery_context=Some(c.clone());s.lock().unwrap().fence_shutdown();
        assert!(!c.resume_pending());assert!(!c.observe_invalid(&s));
    }
    #[tokio::test(flavor="current_thread")]
    async fn wifi_no_snapshot_for_stopped_or_inflight_playback() {
        for phase in ["stopped","ended","idle","loading"] {
            let(s,c,_global)=fixture(false);s.lock().unwrap().playback.phase=phase;
            assert!(c.observe_invalid(&s));assert!(!c.resume_pending());
        }
    }
}
