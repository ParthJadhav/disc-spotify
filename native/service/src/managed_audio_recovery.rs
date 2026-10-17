// Included within managed_audio. One supervisor; requests come only from Select.
type RetryReply = tokio::sync::oneshot::Sender<bool>;
static RETRY: std::sync::Mutex<Option<tokio::sync::mpsc::Sender<RetryReply>>> =
    std::sync::Mutex::new(None);

pub(crate) async fn ensure_available() -> crate::Result<()> {
    if !crate::service_config::settings().is_some_and(|s|s.manage_audio_helper) || available() {
        return Ok(());
    }
    let sender = RETRY.lock().map_err(|_|crate::Failure::new("audio_retry",13))?
        .clone().ok_or_else(||crate::Failure::new("audio_retry",9))?;
    let (reply, wait) = tokio::sync::oneshot::channel();
    sender.try_send(reply).map_err(|_|crate::Failure::new("audio_retry",9))?;
    // Dropping this future closes the reply. No caller task is spawned/detached.
    match tokio::time::timeout(Duration::from_secs(6), wait).await {
        Ok(Ok(true)) if available() => Ok(()),
        _ => Err(crate::Failure::new("audio_retry",9)),
    }
}

impl Owner {
    fn retired_for_retry(&self) -> bool {
        // Child::try_wait positively reaped this exact child. A failed helper
        // may exit nonzero; health and resource custody are separate facts.
        self.exit.is_some() && self.eof == [true;2]
            && fs::symlink_metadata(&self.path).err().map(|e|e.kind())
                == Some(io::ErrorKind::NotFound)
    }
}

fn spawn_configured() -> io::Result<Owner> {
    let settings = crate::service_config::settings().ok_or_else(fault)?;
    let file = executable(&settings.audio_helper)?;
    let mut command = Command::new(format!("/proc/self/fd/{}", file.as_raw_fd()));
    command.env_clear().env("PATH","/nonexistent").env("LANG","C").env("LC_ALL","C");
    Owner::spawn(command,settings.audio_socket.clone(),Some(file))
}

fn retry_diagnostic(joined: bool, eof: bool, absent: bool) {
    if std::env::var_os("DISC_PLAYBACK_DIAGNOSTIC").as_deref()!=Some(std::ffi::OsStr::new("1")){return;}
    let _ = writeln!(io::stderr().lock(),
        "{{\"event\":\"disc_audio_retirement_v1\",\"child_joined\":{},\"both_eof\":{},\"socket_absent\":{}}}",
        joined,eof,absent);
}

pub(crate) async fn run(mut stopped: watch::Receiver<bool>) -> io::Result<()> {
    AVAILABLE.store(false,Ordering::Release);
    let (sender,mut requests)=tokio::sync::mpsc::channel::<RetryReply>(1);
    {
        let mut slot=RETRY.lock().map_err(|_|fault())?;
        if slot.is_some(){return Err(fault());}
        *slot=Some(sender);
    }
    // Keep the register owned until the exact helper has retired at shutdown.
    struct Registration;
    impl Drop for Registration {
        fn drop(&mut self){if let Ok(mut slot)=RETRY.lock(){*slot=None;}AVAILABLE.store(false,Ordering::Release);}
    }
    let _registration=Registration;
    let mut child_signal=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child())?;
    let mut signal_open=true;
    let mut owner=Some(spawn_configured()?);
    let mut retry_allowed=false;
    let mut held=false;
    let mut had_failure=false;
    let mut pending:Option<RetryReply>=None;
    while !*stopped.borrow() {
        if let Some(current)=owner.as_mut().filter(|_|!held) {
            if current.poll().is_err() {
                current.failed=true;had_failure=true;
                let _health=current.shutdown().await;
                retry_allowed=current.retired_for_retry();
                retry_diagnostic(current.exit.is_some(),current.eof==[true;2],
                    fs::symlink_metadata(&current.path).err().map(|e|e.kind())==Some(io::ErrorKind::NotFound));
                if retry_allowed {owner.take();} else {held=true;}
                if let Some(reply)=pending.take(){let _=reply.send(false);}
            } else if current.ready {
                if let Some(reply)=pending.take(){let _=reply.send(true);}
            }
        }
        tokio::select! { biased;
            _=stopped.wait_for(|stop|*stop)=>break,
            request=requests.recv()=>{
                let Some(reply)=request else {break;};
                if reply.is_closed(){continue;}
                if available(){let _=reply.send(true);continue;}
                if pending.is_some() || held {let _=reply.send(false);continue;}
                if owner.is_none() && retry_allowed {
                    // One explicit request, after old Player join in enrollment.
                    // Spawn may race caller cancellation; no media is sent here.
                    retry_allowed=false;
                    match spawn_configured() {
                        Ok(next)=>{owner=Some(next);pending=Some(reply);},
                        Err(_)=>{had_failure=true;held=true;let _=reply.send(false);},
                    }
                } else if owner.as_ref().is_some_and(|o|!o.ready) {
                    pending=Some(reply);
                } else {let _=reply.send(false);}
            },
            signal=child_signal.recv(),if signal_open=>{signal_open=signal.is_some();},
            _=async {
                if let Some(current)=owner.as_ref().filter(|_|!held) {
                    // One identity audit/s; pipe EOF and SIGCHLD wake immediately.
                    let deadline=if current.ready {Instant::now()+Duration::from_secs(1)} else {current.deadline};
                    current.activity(deadline).await;
                } else { std::future::pending::<()>().await; }
            }=>{},
        }
    }
    if let Some(reply)=pending.take(){let _=reply.send(false);}
    let clean=if let Some(current)=owner.as_mut(){current.shutdown().await.is_ok()}else{!held};
    // A recovered helper does not erase an earlier negative shutdown outcome.
    if clean && !had_failure {Ok(())} else {Err(fault())}
}
