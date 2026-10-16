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
pub(super) struct Context {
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
        Self { intent: Mutex::new(Intent { held, ..Default::default() }), global_stop, local_stop, wake, delay, fixture, continuation }
    }
    pub fn invalidating(&self) -> bool { self.intent.lock().unwrap_or_else(|e|e.into_inner()).positive_invalid }
    pub fn logout(&self) -> bool { self.intent.lock().unwrap_or_else(|e|e.into_inner()).logout }
    pub fn request_logout(&self) -> bool {
        let mut i=self.intent.lock().unwrap_or_else(|e|e.into_inner());
        let fresh=!i.logout; i.logout=true; drop(i);
        self.wake.send_modify(|v|*v=v.saturating_add(1)); fresh
    }
    pub fn request_stop(&self) { self.intent.lock().unwrap_or_else(|e|e.into_inner()).stop=true; }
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
