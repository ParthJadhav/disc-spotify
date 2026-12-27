// Included within managed_audio. One supervisor for Select, Resume and automatic restore.
type RetryReply = tokio::sync::oneshot::Sender<bool>;
static RETRY: std::sync::Mutex<Option<tokio::sync::mpsc::Sender<RetryReply>>> =
    std::sync::Mutex::new(None);

/// The decoder runs on its own synchronous thread. Use the same supervisor
/// and retirement checks as a fresh play, without queuing behind another play.
pub(crate) fn request_replacement() -> Option<tokio::sync::oneshot::Receiver<bool>> {
    let (reply, result) = tokio::sync::oneshot::channel();
    RETRY.lock().ok()?.as_ref()?.try_send(reply).ok()?;
    Some(result)
}

pub(crate) async fn ensure_available() -> crate::Result<()> {
    if !crate::service_config::settings().is_some_and(|s|s.manage_audio_helper) {
        return Ok(());
    }
    let sender = RETRY.lock().map_err(|_|crate::Failure::new("audio_retry",13))?
        .clone().ok_or_else(||crate::Failure::new("audio_retry",9))?;
    request_helper(&sender).await
}

async fn request_helper(sender: &tokio::sync::mpsc::Sender<RetryReply>) -> crate::Result<()> {
    // Stop can close a reply while it still occupies the single queue slot
    // during retirement. Share one deadline across enqueue and readiness.
    let (reply, wait) = tokio::sync::oneshot::channel();
    let request = async { sender.send(reply).await.is_ok() && wait.await.unwrap_or(false) };
    match tokio::time::timeout(Duration::from_secs(6), request).await {
        Ok(true) if available() => Ok(()),
        _ => Err(crate::Failure::new("audio_retry",9)),
    }
}

impl Owner {
    fn retired_for_retry(&mut self) -> bool {
        if self.exit.is_some() && self.eof==[true;2] {
            if let Some(identity)=self.socket {
                if socket_identity(&self.path).is_ok_and(|current|current==identity) {let _=fs::remove_file(&self.path);}
            } else if let Some(startup) = self.startup_socket.take() {
                // Death before LISTENING left no published identity. Try the
                // boot orphan check once. A refusal must not turn into an
                // unlink on a later audit after a replacement has closed.
                let _ = startup.recover(&self.path);
            }
        }
        // Child::try_wait positively reaped this exact child. A failed helper
        // may exit nonzero; health and resource custody are separate facts.
        self.exit.is_some() && self.eof == [true;2]
            && fs::symlink_metadata(&self.path).err().map(|e|e.kind())
                == Some(io::ErrorKind::NotFound)
    }
}

fn retry_delay(attempt:u8)->Duration {Duration::from_secs(1u64<<attempt.saturating_sub(1).min(5))}

fn spawn_configured() -> io::Result<Owner> {
    let settings = crate::service_config::settings().ok_or_else(fault)?;
    let file = executable(&settings.audio_helper)?;
    let mut command = Command::new(format!("/proc/self/fd/{}", file.as_raw_fd()));
    command.env_clear().env("PATH","/nonexistent").env("LANG","C").env("LC_ALL","C");
    if crate::helper_timing::enabled() {
        command.env("DISC_PLAYBACK_DIAGNOSTIC", "1");
    }
    Owner::spawn(command,settings.audio_socket.clone(),Some(file))
}

fn retry_diagnostic(joined: bool, eof: bool, absent: bool) {
    if std::env::var_os("DISC_PLAYBACK_DIAGNOSTIC").as_deref()!=Some(std::ffi::OsStr::new("1")){return;}
    librespot_core::disc_eprintln!(
        "{{\"event\":\"disc_audio_retirement_v1\",\"child_joined\":{},\"both_eof\":{},\"socket_absent\":{}}}",
        joined,eof,absent);
}

pub(crate) async fn run(stopped: watch::Receiver<bool>) -> io::Result<()> {
    supervise_helper(stopped,spawn_configured).await
}
async fn supervise_helper(mut stopped:watch::Receiver<bool>,mut spawn:impl FnMut()->io::Result<Owner>)->io::Result<()> {
    let (sender,mut requests)=tokio::sync::mpsc::channel::<RetryReply>(1);
    {
        let mut slot=RETRY.lock().map_err(|_|fault())?;
        if slot.is_some(){return Err(fault());}
        readiness().take();
        *slot=Some(sender);
    }
    // Keep the register owned until the exact helper has retired at shutdown.
    struct Registration;
    impl Drop for Registration {
        fn drop(&mut self){if let Ok(mut slot)=RETRY.lock(){readiness().take();*slot=None;}}
    }
    let _registration=Registration;
    let mut child_signal=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child())?;
    let mut signal_open=true;
    let mut owner=spawn().ok();
    let mut retry_allowed=owner.is_none();
    let mut had_failure=owner.is_none();
    let mut held_until:Option<tokio::time::Instant>=None;
    let mut retirement_attempts=0u8;
    let mut spawn_attempts=0u8;
    let mut retry_at=tokio::time::Instant::now();
    let mut pending:Option<RetryReply>=None;
    while !*stopped.borrow() {
        let inspect=held_until.is_none_or(|at|retirement_attempts<3 && tokio::time::Instant::now()>=at);
        if let Some(current)=owner.as_mut().filter(|_|inspect) {
            let was_ready = current.ready && !current.stopping;
            let unhealthy = current.poll().is_err();
            let revoked = current.ready && !current.stopping && !available();
            if unhealthy || revoked {
                current.failed=true;had_failure=true;
                let _health=current.shutdown().await;
                retry_allowed=current.retired_for_retry();
                retry_diagnostic(current.exit.is_some(),current.eof==[true;2],
                    fs::symlink_metadata(&current.path).err().map(|e|e.kind())==Some(io::ErrorKind::NotFound));
                if retry_allowed {owner.take();held_until=None;retirement_attempts=0;}
                else {
                    retirement_attempts=retirement_attempts.saturating_add(1);
                    held_until=Some(tokio::time::Instant::now()+retry_delay(retirement_attempts));
                }
                // The request can reach us before the EOF or SIGCHLD of a
                // previously ready helper. It belongs to the replacement.
                // A request waiting for its own failed launch still fails.
                if !(was_ready || revoked) || !retry_allowed {
                    if let Some(reply)=pending.take(){let _=reply.send(false);}
                } else {
                    spawn_attempts=0;
                }
            } else if current.ready {
                if let Some(reply)=pending.take(){let _=reply.send(true);}
            }
        }
        if *stopped.borrow() {break;}
        // Stop, logout or a timeout can drop the caller during backoff.
        // Keep retry_at in force, but do not start a helper for a closed reply.
        pending.take_if(|reply| reply.is_closed());
        if owner.is_none() && retry_allowed && pending.is_some() && tokio::time::Instant::now()>=retry_at {
            spawn_attempts+=1;
            match spawn() {
                Ok(next)=>{owner=Some(next);retry_allowed=false;continue;},
                Err(_)=>{
                    had_failure=true;retry_at=tokio::time::Instant::now()+retry_delay(spawn_attempts);
                    if spawn_attempts>=3 {if let Some(reply)=pending.take(){let _=reply.send(false);}}
                },
            }
        }
        tokio::select! { biased;
            _=stopped.wait_for(|stop|*stop)=>break,
            request=requests.recv()=>{
                let Some(reply)=request else {break;};
                if reply.is_closed(){continue;}
                // Always poll the owned child and its listener on the next
                // iteration before confirming readiness, even on a warm start.
                // A new Play can wake us before the previous retry timer.
                pending.take_if(|previous| previous.is_closed());
                if pending.is_some() {let _=reply.send(false);continue;}
                if held_until.is_some() && retirement_attempts>=3 {
                    retirement_attempts=0;
                    held_until=Some(tokio::time::Instant::now()+retry_delay(1));
                }
                if owner.is_none() && retry_allowed {spawn_attempts=0;}
                pending=Some(reply);
            },
            _=async {
                if let Some(at)=held_until.filter(|_|retirement_attempts<3) {tokio::time::sleep_until(at).await;}
                else if owner.is_none() && pending.is_some() && retry_allowed {tokio::time::sleep_until(retry_at).await;}
                else {std::future::pending::<()>().await;}
            }=>{},
            signal=child_signal.recv(),if signal_open=>{signal_open=signal.is_some();},
            _=async {
                if let Some(current)=owner.as_ref().filter(|_|held_until.is_none()) {
                    // One identity audit/s; pipe EOF and SIGCHLD wake immediately.
                    let deadline=if current.ready {Instant::now()+Duration::from_secs(1)} else {current.deadline};
                    current.activity(deadline).await;
                } else { std::future::pending::<()>().await; }
            }=>{},
        }
    }
    if let Some(reply)=pending.take(){let _=reply.send(false);}
    let clean=if let Some(current)=owner.as_mut(){current.shutdown().await.is_ok()}else{held_until.is_none()};
    // A recovered helper does not erase an earlier negative shutdown outcome.
    if clean && !had_failure {Ok(())} else {Err(fault())}
}
