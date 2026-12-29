//! Standalone actor probes for host qualification.
use super::*;

pub(crate) async fn run_interrupt_fixture() -> Result<()> {
    run(true).await
}
pub(crate) async fn session_recovery_fixture_checks() -> Result<Value> { recovery_fixtures::checks().await }
pub(crate) async fn catalog_paging_fixture_checks() -> Result<Value> { paging_fixtures::checks().await }
pub(crate) async fn logout_state_fixture_checks() -> Result<Value> { paging_fixtures::logout_state_checks().await }
pub(crate) async fn run(fixture: bool) -> Result<()> {
    let counts = Arc::new(Mutex::new(Stats::default()));
    let result = run_inner(fixture, counts.clone()).await;
    librespot_core::disc_println!("{}", summary(fixture, &result, &counts));
    result
}
async fn run_inner(fixture: bool, counts: Counters) -> Result<()> {
    if crate::service_config::persistent() {
        crate::service_config::guard()?;
    } else {
        host_only(fixture)?;
    }
    unsafe {
        libc::umask(0o077);
    }
    let scenario = scenario(fixture)?;
    if fixture {
        let checks = fixture_checks()?
            + fixture_control_checks().await?
            + fixture_interrupt_checks().await?;
        counts.lock().unwrap_or_else(|e| e.into_inner()).checks = checks;
    }
    let mut random = [0; 24];
    openssl::rand::rand_bytes(&mut random).map_err(|_| Failure::new("enrollment", 13))?;
    let instance = random[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let epoch =
        (u64::from_be_bytes(random[16..].try_into().unwrap()) & ((1u64 << 52) - 1)) | (1u64 << 52);
    let state = Arc::new(Mutex::new(State::new(instance, epoch)));
    state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .playback_enabled = true;
    state.lock().unwrap_or_else(|e|e.into_inner()).paging_enabled=!fixture;
    let socket = SocketOwner::bind()?;
    let (sender, receiver) = mpsc::channel(1);
    let (control_sender, control_receiver) = mpsc::channel(1);
    let (stop, stopped) = watch::channel(false);
    let (cancel, control) = watch::channel(None);
    let work = worker(
        fixture,
        scenario,
        state.clone(),
        counts.clone(),
        receiver,
        control_receiver,
        stopped,
        control,
    );
    tokio::pin!(work);
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    let lifetime = async {
        if !crate::service_config::persistent() {
            tokio::time::sleep(Duration::from_secs(if fixture { 90 } else { 540 })).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    let mut terminate_signal = if crate::service_config::persistent() {
        Some(
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .map_err(|_| Failure::new("resident_service", 13))?,
        )
    } else {
        None
    };
    let terminate = async {
        if let Some(signal) = terminate_signal.as_mut() {
            signal.recv().await;
            Ok::<(), Failure>(())
        } else {
            std::future::pending::<Result<()>>().await
        }
    };
    tokio::pin!(terminate);
    tokio::pin!(lifetime);
    let mut handlers = tokio::task::JoinSet::new();
    if crate::service_config::persistent() {
        librespot_core::disc_println!(
            "{}",
            json!({"event":"resident_service_ready","persistent":true,"simulation_discard":crate::service_config::settings().unwrap().discard_audio,"socket_ready":true,"lifetime_bounded":false})
        );
    } else {
        librespot_core::disc_println!(
            "{}",
            json!({"event":"qualification_enrollment_ready","fixture_only":fixture,"socket_ready":true,
        "outer_lifetime_seconds":if fixture{90}else{540},"authenticated_lifetime_seconds":if fixture{60}else{180},"hardware_actions":0})
        );
    }
    let (result, ended) = loop {
        tokio::select! {biased;
            _=&mut interrupt=>break (None,false),signal=&mut terminate=>break (signal.err().map(Err),false),_=&mut lifetime=>break (None,false),result=&mut work=>break (Some(result),true),
            _=handlers.join_next(),if !handlers.is_empty()=>{},
            accepted=socket.listener.accept()=>{
                let(stream,_)=match accepted{Ok(value)=>value,
                    Err(error) if transient_accept(&error)=>{accept_diagnostic(&error);tokio::time::sleep(Duration::from_millis(100)).await;continue;},
                    Err(_)=>break (Some(Err(Failure::new("enrollment",13))),false)};
                admit_client(&mut handlers, stream, &state, &sender, &control_sender, &cancel, &counts);
            },
        }
    };
    stop.send_replace(true);
    drop(socket);
    drop(sender);
    handlers.abort_all();
    while handlers.join_next().await.is_some() {}
    // In particular, a running commit is awaited here instead of detaching its owner at a deadline.
    let cleanup = if ended { Ok(()) } else { work.await };
    result.unwrap_or(cleanup)
}

// Send the original bytes through the normal handler. Parsing into Value first
// would silently discard duplicate keys.
pub(super) async fn wire_reply(raw: &[u8]) -> std::io::Result<Value> {
    wire_reply_with_state(raw, State::new("a".repeat(32), 7)).await
}

#[cfg(test)]
pub(super) async fn info_reply(version: u8, state: State) -> Value {
    let raw = serde_json::to_vec(&json!({"v": version, "command": "info"})).unwrap();
    wire_reply_with_state(&raw, state).await.unwrap()
}

async fn wire_reply_with_state(raw: &[u8], state: State) -> std::io::Result<Value> {
    let (mut client, stream) = UnixStream::pair()?;
    let state = Arc::new(Mutex::new(state));
    let counts = Arc::new(Mutex::new(Stats::default()));
    let (jobs, queued) = mpsc::channel(1);
    let (controls, pending) = mpsc::channel(1);
    let (cancel, cancellation) = watch::channel(None);
    client.write_all(raw).await?;
    client.write_all(b"\n").await?;
    ipc::handle(stream, state, jobs, controls, cancel, counts, false).await;
    if !queued.is_empty() || !pending.is_empty() || cancellation.borrow().is_some() {
        return Err(std::io::Error::other("read request triggered work"));
    }
    let mut reply = Vec::new();
    client.read_to_end(&mut reply).await?;
    let line = reply.strip_suffix(b"\n").ok_or(std::io::ErrorKind::UnexpectedEof)?;
    Ok(serde_json::from_slice(line)?)
}

#[tokio::test]
async fn malformed_reads_expose_no_catalog_state() {
    for v in [7, 8] {
        for command in ["track_durations", "catalog_geometry", "completion"] {
            for key in ["generation", "offset", "query", "unknown"] {
                let mut request = json!({
                    "v": v, "command": command, "instance_id": "a".repeat(32),
                    "generation": 7, "offset": 5
                });
                request[key] = Value::Null;
                let raw = serde_json::to_vec(&request).unwrap();
                assert!(serde_json::from_slice::<Request>(&raw).is_err());
                let expected = json!({
                    "v": v, "ok": false, "accepted": false, "error": "invalid_request", (command): null
                });
                assert_eq!(wire_reply(&raw).await.unwrap(), expected, "{request}");
            }
        }
    }
}

#[tokio::test]
async fn completion_wire_contract() {
    if let Err(error) = completion_wire_fixture_checks().await {
        panic!("{} failed with code {}", error.phase, error.kind);
    }
}

pub(crate) async fn completion_wire_fixture_checks() -> Result<u32> {
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<()> {
        if !passed { return Err(Failure::new("enrollment_fixture",13)); }
        checks += 1; Ok(())
    };
    let state = Arc::new(Mutex::new(State::new(
        "0123456789abcdef0123456789abcdef".into(),12345)));
    let counts = Arc::new(Mutex::new(Stats::default()));
    let (jobs, mut receiver) = mpsc::channel(1);
    let (controls, mut control_receiver) = mpsc::channel(1);
    let (cancel, cancellation) = watch::channel(None);
    let request = |value: Value| serde_json::from_value::<Request>(value)
        .map_err(|_| Failure::new("enrollment_fixture",13));
    // A read is still available while mutation admission/auth is closed. It
    // must not consume jobs, manufacture authorization or queue Player controls.
    {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        // This fixture checks the base v7 INFO capabilities regardless of the runner's environment.
        s.queue.enabled = false;
        s.artwork.enabled = false;
        s.mutations_closed = true;
        s.jobs = MAX_JOBS;
        s.busy = true;
    }
    let before = serde_json::to_value(&*state.lock().unwrap_or_else(|e| e.into_inner()))
        .map_err(|_| Failure::new("enrollment_fixture",13))?;
    let reply = dispatch(request(json!({"v":7,"command":"completion"}))?,
        &state,&jobs,&controls,&cancel,&counts);
    let expected = json!({"v":7,"ok":true,"accepted":false,"error":null,
        "completion":{"schema_version":1,"generation":0,"reason":"none",
            "terminal_observed":false,"decoder_integrity_verified":false,
            "sink_stop_ack":false,"helper_stop_ack":false,"failed":false,
            "pcm_samples":0,"pcm_nonzero":0}});
    check(reply == expected)?;
    check(reply.as_object().is_some_and(|v|v.len()==5)
        && reply["completion"].as_object().is_some_and(|v|v.len()==10))?;
    let no_pcm = completion_reply(Ok(CompletionView {
        generation:1, reason:"no_pcm_output", terminal_observed:true, failed:true,
        ..CompletionView::default()
    }));
    check(no_pcm["ok"] == true && no_pcm["completion"]["reason"] == "no_pcm_output"
        && no_pcm["completion"]["failed"] == true && no_pcm["completion"]["pcm_samples"] == 0)?;
    check(serde_json::to_value(&*state.lock().unwrap_or_else(|e| e.into_inner()))
        .map_err(|_| Failure::new("enrollment_fixture",13))? == before)?;
    check(receiver.try_recv().is_err() && control_receiver.try_recv().is_err()
        && cancellation.borrow().is_none())?;
    {
        let s=state.lock().unwrap_or_else(|e| e.into_inner());
        check(s.jobs==MAX_JOBS && s.mutations_closed && !s.control_queued
            && s.authorization.id==0 && !s.grant_present && s.private.is_none())?;
    }
    // Parameter smuggling, null fields, duplicate keys and unknown fields never
    // reach a snapshot or actor mutation, and reveal no default state on refusal.
    for value in [
        json!({"v":7,"command":"completion","query":"synthetic"}),
        json!({"v":7,"command":"completion","offset":0}),
        json!({"v":7,"command":"completion","index":0}),
        json!({"v":7,"command":"completion","generation":0}),
        json!({"v":7,"command":"completion","instance_id":"0123456789abcdef0123456789abcdef"}),
        json!({"v":7,"command":"completion","authorization_id":1}),
    ] {
        let response=dispatch(request(value)?,&state,&jobs,&controls,&cancel,&counts);
        check(response==completion_reply(Err("invalid_parameters")))?;
    }
    let unsupported=dispatch(request(json!({"v":6,"command":"completion"}))?,
        &state,&jobs,&controls,&cancel,&counts);
    check(unsupported==completion_reply(Err("unsupported_version")))?;
    for raw in [
        br#"{"v":7,"command":"completion","query":null}"#.as_slice(),
        br#"{"v":7,"command":"completion","unknown":1}"#,
        br#"{"v":7,"command":"completion","command":"completion"}"#,
        br#"{"v":7,"v":7,"command":"completion"}"#,
    ] {
        check(serde_json::from_slice::<Request>(raw).is_err())?;
        let reply = wire_reply(raw).await.map_err(|_| Failure::new("enrollment_fixture", 13))?;
        check(reply == json!({
            "v": 7, "ok": false, "accepted": false, "error": "invalid_request", "completion": null
        }))?;
    }
    let status = wire_reply(br#"{"v":7,"command":"status","unknown":1}"#).await
        .map_err(|_| Failure::new("enrollment_fixture", 13))?;
    check(status["error"] == "invalid_request" && status.get("completion").is_none() && status["state"].is_object())?;
    // Field sets stay exact: INFO4, state14 with the next-link witness, playback9, root5.
    for command in ["info","status"] {
        let response=dispatch(request(json!({"v":7,"command":command}))?,
            &state,&jobs,&controls,&cancel,&counts);
        check(response.as_object().is_some_and(|v|v.len()==5 && !v.contains_key("completion")))?;
        if command=="info" {
            check(response == json!({"v":7,"ok":true,"accepted":false,"error":null,
                "info":{"client_id":CLIENT,"pairing_url":crate::protocol::PAIRING_URL,
                    "backend":"native","instance_id":"0123456789abcdef0123456789abcdef",
                    "capabilities":{"page":20,"position":1,"search_categories":1,"recent":1,"filter":1,"lyrics":1,"seek":1}}}))?;
        } else {
            let fields = ["phase","busy","generation","query","offset","tracks","has_more",
                "error","load_queued","grant_present","authorization","paging_qualified",
                "native_next_link_body_validated","playback"];
            let playback_fields = ["phase","generation","pcm_samples","pcm_nonzero","sink_running",
                "failed","control_pending","join_complete","load_pending","position_ms","duration_ms"];
            check(response == json!({"v":7,"ok":true,"accepted":false,"error":null,"state":before})
                && response["state"].as_object().is_some_and(|v|v.len()==14
                    && fields.iter().all(|key|v.contains_key(*key)))
                && response["state"]["native_next_link_body_validated"]==false
                && response["state"]["playback"].as_object().is_some_and(|v|v.len()==11
                    && playback_fields.iter().all(|key|v.contains_key(*key))))?;
        }
    }
    // Fail closed if a future backend accidentally certifies decoder integrity
    // or publishes a reason/counter shape outside this explicit wire contract.
    check(completion_reply(Ok(CompletionView {decoder_integrity_verified:true,
        ..CompletionView::default()}))==completion_reply(Err("completion_unavailable")))?;
    check(completion_reply(Ok(CompletionView {reason:"unknown_backend_reason",
        ..CompletionView::default()}))==completion_reply(Err("completion_unavailable")))?;
    check(completion_reply(Ok(CompletionView {pcm_samples:1,pcm_nonzero:2,
        ..CompletionView::default()}))==completion_reply(Err("completion_unavailable")))?;
    check(receiver.try_recv().is_err() && control_receiver.try_recv().is_err()
        && cancellation.borrow().is_none())?;
    Ok(checks)
}

pub(crate) async fn playback_wire_fixture_checks() -> Result<u32> {
    Ok(fixture_checks()? + fixture_control_checks().await? + fixture_interrupt_checks().await?)
}

fn fixture_checks() -> Result<u32> {
    let mut checks = 0;
    let mut check = |value: bool| -> Result<()> {
        if !value {
            return Err(Failure::new("enrollment_fixture", 13));
        }
        checks += 1;
        Ok(())
    };
    let instance = "0123456789abcdef0123456789abcdef";
    let state = Arc::new(Mutex::new(State::new(instance.into(), 12345)));
    {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        s.busy = false;
        s.phase = "signed_out";
        s.enrollment_allowed = true;
    }
    let counts = Arc::new(Mutex::new(Stats::default()));
    let (jobs, mut receiver) = mpsc::channel(1);
    let (playback_controls, mut playback_receiver) = mpsc::channel(1);
    let (cancel, _) = watch::channel(None);
    let request = |value: Value| {
        serde_json::from_value::<Request>(value).map_err(|_| Failure::new("enrollment_fixture", 13))
    };
    check(
        request(json!({"v":7,"command":"authorize","instance_id":instance}))?
            .validate()
            .is_ok(),
    )?;
    check(request(json!({"v":4,"command":"status"}))?.validate() == Err("unsupported_version"))?;
    for value in [
        json!({"v":7,"command":"authorize"}),
        json!({"v":7,"command":"pairing","instance_id":instance,"authorization_id":0}),
        json!({"v":7,"command":"cancel_authorization","instance_id":instance}),
        json!({"v":7,"command":"authorize","instance_id":instance,"index":1}),
    ] {
        check(request(value)?.validate().is_err())?;
    }
    check(request(json!({"v":7,"command":"status","query":null})).is_err())?;
    check(request(json!({"v":7,"command":"status","user_code":"TEST-CODE"})).is_err())?;
    check(
        dispatch(
            request(
                json!({"v":7,"command":"authorize","instance_id":"ffffffffffffffffffffffffffffffff"}),
            )?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "stale_instance",
    )?;
    check(
        dispatch(
            request(json!({"v":7,"command":"authorize","instance_id":instance}))?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["accepted"]
            == true,
    )?;
    let id = match receiver.try_recv() {
        Ok(Job::Authorize(id)) => id,
        _ => return Err(Failure::new("enrollment_fixture", 13)),
    };
    check(id == 1)?;
    check(
        dispatch(
            request(json!({"v":7,"command":"authorize","instance_id":instance}))?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "busy",
    )?;
    check(receiver.try_recv().is_err())?;
    {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        s.auth_phase("awaiting_user", true);
        s.authorization.cancelable = true;
        s.authorization.phone_url = "https://spotify.com/pair".into();
        s.private = Some(PrivatePair {
            code: Zeroizing::new("TEST-CODE".into()),
            uri: "https://spotify.com/pair".into(),
            deadline: Instant::now() + Duration::from_secs(2),
        });
    }
    let public = dispatch(
        request(json!({"v":7,"command":"status"}))?,
        &state,
        &jobs,
        &playback_controls,
        &cancel,
        &counts,
    );
    check(!public.to_string().contains("TEST-CODE"))?;
    check(public["state"].as_object().is_some_and(|o| o.len() == 14))?;
    check(
        public["state"]["authorization"]
            .as_object()
            .is_some_and(|o| o.len() == 6),
    )?;
    check(
        dispatch(
            request(
                json!({"v":7,"command":"pairing","instance_id":instance,"authorization_id":2}),
            )?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "stale_authorization",
    )?;
    let mut paired = dispatch(
        request(json!({"v":7,"command":"pairing","instance_id":instance,"authorization_id":id}))?,
        &state,
        &jobs,
        &playback_controls,
        &cancel,
        &counts,
    );
    check(paired["pairing"]["user_code"] == "TEST-CODE")?;
    if let Some(Value::String(code)) = paired.pointer_mut("/pairing/user_code") {
        code.zeroize();
    }
    check(
        dispatch(
            request(
                json!({"v":7,"command":"cancel_authorization","instance_id":instance,"authorization_id":id}),
            )?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["accepted"]
            == true,
    )?;
    check(*cancel.borrow() == Some(id))?;
    check(
        state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .private
            .is_none(),
    )?;
    check(
        dispatch(
            request(
                json!({"v":7,"command":"pairing","instance_id":instance,"authorization_id":id}),
            )?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "pairing_unavailable",
    )?;
    check(
        dispatch(
            request(
                json!({"v":7,"command":"cancel_authorization","instance_id":instance,"authorization_id":id}),
            )?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "authorization_not_cancelable",
    )?;
    {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        s.auth_phase("canceled", false);
    }
    check(
        dispatch(
            request(json!({"v":7,"command":"authorize","instance_id":instance}))?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["accepted"]
            == true,
    )?;
    check(
        state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .authorization
            .id
            == 2,
    )?;
    // The worker took the second job before trying to save its grant.
    check(matches!(receiver.try_recv(), Ok(Job::Authorize(2))))?;
    {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        s.auth_phase("saving", true);
    }
    check(
        dispatch(
            request(json!({"v":7,"command":"authorize","instance_id":instance}))?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "busy",
    )?;
    check(
        dispatch(
            request(
                json!({"v":7,"command":"cancel_authorization","instance_id":instance,"authorization_id":2}),
            )?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "authorization_not_cancelable",
    )?;
    // Recovery is still required if neither a grant nor permission to
    // enroll is available. No authorization or logout may be queued.
    let unavailable = Arc::new(Mutex::new(State::new(instance.into(), 12345)));
    {
        let mut s = unavailable.lock().unwrap_or_else(|e| e.into_inner());
        s.auth_phase("error", false);
        s.enrollment_allowed = false;
    }
    for action in [
        json!({"v":7,"command":"authorize","instance_id":instance}),
        json!({"v":7,"command":"logout","instance_id":instance,"generation":0}),
    ] {
        let reply = dispatch(request(action)?, &unavailable, &jobs, &playback_controls, &cancel, &counts);
        check(reply["error"] == "recovery_required" && reply["accepted"] == false)?;
    }
    check(receiver.try_recv().is_err() && playback_receiver.try_recv().is_err())?;

    recovery(&state, &counts, "save_unconfirmed");
    {
        let s = state.lock().unwrap_or_else(|e| e.into_inner());
        check(s.error == Some("vault_unconfirmed") && !s.grant_present
            && s.refused_grant && s.enrollment_allowed && !s.busy)?;
    }
    // A retry must enqueue a fresh attempt. Its worker erases the refused
    // grant before starting another authorization.
    check(
        dispatch(
            request(json!({"v":7,"command":"authorize","instance_id":instance}))?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["accepted"]
            == true,
    )?;
    check(matches!(receiver.try_recv(), Ok(Job::Authorize(3))))?;
    recovery(&state, &counts, "save_unconfirmed");
    check(
        dispatch(
            request(json!({"v":7,"command":"logout","instance_id":instance,"generation":0}))?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["accepted"]
            == true,
    )?;
    check(matches!(playback_receiver.try_recv(), Ok(Control {
        kind: ControlKind::Logout, generation: 0
    })))?;
    check(summary(true, &Ok(()), &counts)["success"] == false)?;
    let mut s = State::new(instance.into(), 777);
    s.auth_phase("awaiting_user", true);
    s.authorization.cancelable = true;
    s.private = Some(PrivatePair {
        code: Zeroizing::new("TEST-CODE".into()),
        uri: "https://spotify.com/pair".into(),
        deadline: Instant::now(),
    });
    s.refresh();
    check(
        s.private.is_none()
            && s.authorization.remaining_ms == 0
            && s.authorization.phone_url.is_empty()
            && !s.authorization.cancelable,
    )?;
    check(fixture_valid(&fixture_payload()))?;
    let mut wrong = fixture_payload();
    wrong.device_id = "ffffffff-ffff-4fff-8fff-ffffffffffff".into();
    check(!fixture_valid(&wrong))?;
    let fresh = Stats::default();
    check(
        !fresh.playback_started
            && !fresh.playback_join_complete
            && fresh.pcm_samples_numeric == 0
            && fresh.enrollments_completed == 0,
    )?;
    for command in ["pause", "resume", "stop"] {
        check(
            request(json!({"v":7,"command":command,"instance_id":instance,"generation":1}))?
                .validate()
                .is_ok(),
        )?;
        for invalid in [
            json!({"v":7,"command":command,"generation":1}),
            json!({"v":7,"command":command,"instance_id":instance}),
            json!({"v":7,"command":command,"instance_id":instance,"generation":1,"index":0}),
            json!({"v":7,"command":command,"instance_id":instance,"generation":1,"authorization_id":1}),
        ] {
            check(request(invalid)?.validate().is_err())?;
        }
    }
    check(request(json!({"v":5,"command":"status"}))?.validate() == Err("unsupported_version"))?;
    let controls = Arc::new(Mutex::new(State::new(instance.into(), 123)));
    {
        let mut s = controls.lock().unwrap_or_else(|e| e.into_inner());
        s.grant_present = true;
        s.busy = false;
        s.phase = "ready";
        s.work = WorkKind::None;
        s.tracks_mut().push(Row {
                    art: Default::default(),
            uri: "spotify:track:14XWXWv5FoCbFzLksawpEe".into(),
            title: "Synthetic".into(),
            artist: "Synthetic".into(),
            duration_ms: None,
        });
    }
    let (control_jobs, mut queued) = mpsc::channel(1);
    for command in ["pause", "resume", "stop"] {
        check(
            dispatch(
                request(json!({"v":7,"command":command,"instance_id":instance,"generation":0}))?,
                &controls,
                &control_jobs,
                &playback_controls,
                &cancel,
                &counts,
            )["error"]
                == "playback_unqualified",
        )?;
    }
    check(
        dispatch(
            request(json!({"v":7,"command":"select","generation":123,"index":0}))?,
            &controls,
            &control_jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "playback_unqualified",
    )?;
    check(queued.try_recv().is_err())?;
    {
        let mut s = controls.lock().unwrap_or_else(|e| e.into_inner());
        // Pure request-gating fixture only: no native Player or output proof is made.
        s.playback_enabled = true;
        s.playback.phase = "playing";
        s.playback.generation = 7;
    }
    check(
        dispatch(
            request(
                json!({"v":7,"command":"pause","instance_id":"ffffffffffffffffffffffffffffffff","generation":7}),
            )?,
            &controls,
            &control_jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "stale_instance",
    )?;
    check(
        dispatch(
            request(json!({"v":7,"command":"pause","instance_id":instance,"generation":6}))?,
            &controls,
            &control_jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "stale_playback",
    )?;
    check(
        dispatch(
            request(json!({"v":7,"command":"select","generation":123,"index":0}))?,
            &controls,
            &control_jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "playback_busy",
    )?;
    let ack = dispatch(
        request(json!({"v":7,"command":"pause","instance_id":instance,"generation":7}))?,
        &controls,
        &control_jobs,
        &playback_controls,
        &cancel,
        &counts,
    );
    check(
        ack["accepted"] == true
            && ack["state"]["phase"] == "ready"
            && ack["state"]["playback"]["phase"] == "playing",
    )?;
    check(matches!(
        playback_receiver.try_recv(),
        Ok(Control {
            kind: ControlKind::Pause,
            ..
        })
    ))?;
    check(
        dispatch(
            request(json!({"v":7,"command":"resume","instance_id":instance,"generation":7}))?,
            &controls,
            &control_jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "busy",
    )?;
    {
        let mut s = controls.lock().unwrap_or_else(|e| e.into_inner());
        s.control_queued = false;
        s.playback.control_pending = false;
        s.busy = true;
        s.work = WorkKind::Catalog;
        s.phase = "searching";
    }
    check(
        dispatch(
            request(json!({"v":7,"command":"pause","instance_id":instance,"generation":7}))?,
            &controls,
            &control_jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["accepted"]
            == true,
    )?;
    check(
        matches!(
            playback_receiver.try_recv(),
            Ok(Control {
                kind: ControlKind::Pause,
                ..
            })
        ) && queued.try_recv().is_err(),
    )?;
    {
        let mut s = controls.lock().unwrap_or_else(|e| e.into_inner());
        s.control_queued = false;
        s.playback = PlaybackView::default();
        s.work = WorkKind::Select;
        s.load_queued = true;
        s.phase = "ready";
    }
    let stop = dispatch(
        request(json!({"v":7,"command":"stop","instance_id":instance,"generation":0}))?,
        &controls,
        &control_jobs,
        &playback_controls,
        &cancel,
        &counts,
    );
    check(
        stop["accepted"] == true
            && stop["state"]["busy"] == true
            && stop["state"]["playback"]["phase"] == "idle",
    )?;
    check(
        dispatch(
            request(json!({"v":7,"command":"stop","instance_id":instance,"generation":0}))?,
            &controls,
            &control_jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "busy",
    )?;
    check(matches!(
        playback_receiver.try_recv(),
        Ok(Control {
            kind: ControlKind::Stop,
            generation: 0
        })
    ))?;
    {
        let mut s = controls.lock().unwrap_or_else(|e| e.into_inner());
        s.control_queued = false;
        s.playback.control_pending = false;
        s.work = WorkKind::Vault;
    }
    check(
        dispatch(
            request(json!({"v":7,"command":"logout","instance_id":instance,"generation":0}))?,
            &controls,
            &control_jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "busy",
    )?;
    let author_start = Instant::now();
    let code_deadline = author_start + Duration::from_secs(240);
    let accepted = author_start + Duration::from_secs(239);
    let session_end = accepted + Duration::from_secs(180);
    check(
        session_end > code_deadline
            && session_end.duration_since(accepted) == Duration::from_secs(180),
    )?;
    Ok(checks)
}

async fn fixture_interrupt_checks() -> Result<u32> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let state = Arc::new(Mutex::new(State::new(
        "0123456789abcdef0123456789abcdef".into(),
        10,
    )));
    let counts = Arc::new(Mutex::new(Stats::default()));
    let (_stop, stopping) = watch::channel(false);
    let (_authorization, authorization) = watch::channel(None);
    let (sender, mut controls) = mpsc::channel(1);
    let polled = Arc::new(AtomicBool::new(false));
    let flag = polled.clone();
    let selection = async move {
        flag.store(true, Ordering::SeqCst);
        std::future::pending::<Result<()>>().await
    };
    sender
        .send(Control {
            kind: ControlKind::Stop,
            generation: 0,
        })
        .await
        .map_err(|_| Failure::new("enrollment_fixture", 13))?;
    let stopped = during(
        selection,
        true,
        None,
        &state,
        &counts,
        &mut controls,
        &stopping,
        &authorization,
        None,
    )
    .await?;
    if !matches!(stopped, Operation::Stopped)
        || polled.load(Ordering::SeqCst)
        || state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .playback
            .phase
            != "idle"
    {
        return Err(Failure::new("enrollment_fixture", 13));
    }
    struct DropFlag(Arc<AtomicBool>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let polled = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicBool::new(false));
    let p = polled.clone();
    let d = dropped.clone();
    let signal = sender.clone();
    let catalog = async move {
        let _owner = DropFlag(d);
        p.store(true, Ordering::SeqCst);
        signal
            .try_send(Control {
                kind: ControlKind::Logout,
                generation: 0,
            })
            .map_err(|_| Failure::new("enrollment_fixture", 13))?;
        std::future::pending::<Result<()>>().await
    };
    let logout = during(
        catalog,
        false,
        None,
        &state,
        &counts,
        &mut controls,
        &stopping,
        &authorization,
        None,
    )
    .await?;
    if !matches!(logout, Operation::Logout)
        || !polled.load(Ordering::SeqCst)
        || !dropped.load(Ordering::SeqCst)
        || state.lock().unwrap_or_else(|e| e.into_inner()).work != WorkKind::Logout
    {
        return Err(Failure::new("enrollment_fixture", 13));
    }
    Ok(6)
}
async fn fixture_control_checks() -> Result<u32> {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    let (stopper, stop) = watch::channel(false);
    let (control, receiver) = watch::channel(None);
    let started = Arc::new(AtomicU32::new(0));
    let finished = Arc::new(AtomicU32::new(0));
    let mut cancel = cancellation(stop.clone(), receiver.clone(), 7, None);
    let call = crate::bounded(
        "enrollment_auth",
        1,
        async {
            started.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(100)).await;
            finished.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
        &mut cancel,
    );
    let signal = async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        control.send_replace(Some(7));
    };
    let (result, _) = tokio::join!(call, signal);
    if !matches!(result, Err(Failure { kind: 1, .. }))
        || started.load(Ordering::SeqCst) != 1
        || finished.load(Ordering::SeqCst) != 0
    {
        return Err(Failure::new("enrollment_fixture", 13));
    }
    // A stale attempt cancellation must not cancel the newer attempt.
    let mut current = cancellation(stop, receiver, 8, None);
    let result = crate::bounded(
        "enrollment_auth",
        1,
        async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            Ok(())
        },
        &mut current,
    )
    .await;
    if result.is_err() {
        return Err(Failure::new("enrollment_fixture", 13));
    }
    // Accelerated threshold proves retained join/ownership, not a real fsync fault.
    let held = Arc::new(AtomicBool::new(false));
    let completed = Arc::new(AtomicBool::new(false));
    let operation_count = Arc::new(AtomicU32::new(0));
    let (handoff, arrived) = tokio::sync::oneshot::channel();
    let h = held.clone();
    let c = completed.clone();
    let n = operation_count.clone();
    let operation = owned_fs_until(
        move || {
            n.fetch_add(1, Ordering::SeqCst);
            h.store(true, Ordering::SeqCst);
            let _ = handoff.send(());
            std::thread::sleep(Duration::from_millis(80));
            c.store(true, Ordering::SeqCst);
            h.store(false, Ordering::SeqCst);
            Ok(7u32)
        },
        Duration::from_millis(10),
    );
    let observation = async {
        let _ = arrived.await;
        tokio::time::sleep(Duration::from_millis(25)).await;
        // A stop signal cannot release a running filesystem owner or trigger another call.
        stopper.send_replace(true);
        held.load(Ordering::SeqCst)
            && !completed.load(Ordering::SeqCst)
            && operation_count.load(Ordering::SeqCst) == 1
    };
    let (outcome, still_owned) = tokio::join!(operation, observation);
    let outcome = outcome?;
    if !still_owned
        || !outcome.uncertain
        || outcome.value != Ok(7)
        || !completed.load(Ordering::SeqCst)
        || held.load(Ordering::SeqCst)
        || operation_count.load(Ordering::SeqCst) != 1
    {
        return Err(Failure::new("enrollment_fixture", 13));
    }
    Ok(8)
}

pub(super) async fn authorize(counts: &Counters, cancel: &mut Cancellation, scenario: Scenario) -> Result<Instant> {
    let start = Instant::now();
    crate::bounded(
        "device_authorize",
        1,
        async {
            {
                let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
                counts.authorize_requests = counts.authorize_requests.saturating_add(1);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            Ok(())
        },
        cancel,
    )
    .await?;
    Ok(start + Duration::from_secs(if scenario == Scenario::Expired { 3 } else { 8 }))
}

pub(super) async fn poll(deadline: Instant, stats: &mut flow::Stats, cancel: &mut Cancellation, scenario: Scenario) -> Result<()> {
    crate::bounded(
        "device_poll",
        10,
        async {
            tokio::time::timeout_at(deadline, async {
                stats.poll_requests = stats.poll_requests.saturating_add(1);
                tokio::time::sleep(Duration::from_millis(2000)).await;
                if scenario == Scenario::SlowDown {
                    stats.slow_downs = stats.slow_downs.saturating_add(1);
                    // The same +5 seconds transition, accelerated at 50ms per declared second.
                    let interval = 1u64
                        .checked_add(5)
                        .ok_or_else(|| Failure::new("device_poll", 8))?;
                    tokio::time::sleep(Duration::from_millis(interval * 50)).await;
                }
                if scenario == Scenario::Cancel {
                    std::future::pending::<()>().await;
                }
                stats.poll_requests = stats.poll_requests.saturating_add(1);
                tokio::time::sleep(Duration::from_millis(if scenario == Scenario::Expired {
                    1100
                } else {
                    250
                }))
                .await;
                if Instant::now() >= deadline || scenario == Scenario::Expired {
                    return Err(Failure::new("device_poll", 4));
                }
                if scenario == Scenario::Denied {
                    return Err(Failure::new("device_poll", 7));
                }
                Ok(())
            })
            .await
            .map_err(|_| Failure::new("device_poll", 4))?
        },
        cancel,
    )
    .await
}

pub(super) async fn complete(cancel: &mut Cancellation, scenario: Scenario) -> Result<Authenticated> {
    crate::bounded(
        "enrollment_auth",
        1,
        async {
            tokio::time::sleep(Duration::from_millis(250)).await;
            #[cfg(test)]
            if scenario == Scenario::PremiumRequired {
                return Err(Failure::premium_required());
            }
            if scenario == Scenario::AuthFailed {
                return Err(Failure::new("enrollment_auth", 7));
            }
            Ok(Authenticated {
                session: None,
                payload: fixture_payload(),
            })
        },
        cancel,
    )
    .await
}
