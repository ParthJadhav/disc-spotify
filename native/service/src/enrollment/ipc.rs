//! Bounded catalog connections, request decoding and dispatch to the enrollment actor.
use super::*;

pub(super) fn dispatch(
    request: Request,
    state: &Shared,
    jobs: &mpsc::Sender<Job>,
    playback_controls: &mpsc::Sender<Control>,
    cancel: &watch::Sender<Option<u64>>,
    counts: &Counters,
) -> Value {
    if request.command==Command::Status {return serde_json::to_value(status_reply(request,state,counts)).expect("status serialization");}
    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
    state.refresh();
    let valid = request.validate();
    {
        let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
        counts.checks = if crate::service_config::persistent() {
            counts.checks.saturating_add(1)
        } else {
            counts.checks.saturating_add(1).min(MAX_JOBS)
        };
    }
    if request.command==Command::Lyrics {return lyrics_seek::lyrics_reply(&request,&mut state);}
    if request.command==Command::QueueStatus {return queue_actor::reply(&request,&state);}
    if request.command == Command::CatalogGeometry {
        return catalog_geometry_reply(&request, &state);
    }
    if request.command == Command::TrackDurations {
        return track_durations_reply(&request, &state);
    }
    if request.command == Command::Completion {
        let result = valid.and_then(|_| match &state.playback_handle {
            Some(handle) => handle.completion_snapshot().map_err(|_| "completion_unavailable"),
            None => Ok(CompletionView {
                generation: state.playback.generation,
                failed: state.playback.failed,
                ..CompletionView::default()
            }),
        });
        return completion_reply(result);
    }
    if request.command == Command::Info {
        let info=if valid.is_ok() {
            let mut info=json!({"client_id":CLIENT,"pairing_url":crate::protocol::PAIRING_URL,"backend":"native","instance_id":state.instance});
            info["capabilities"]=json!({"page":catalog::ROWS,"position":1,"lyrics":1,"seek":1});
            if state.queue.enabled {info["capabilities"]["wifi_resume"]=1.into();}
            info["capabilities"]["search_categories"]=1.into();
            info["capabilities"]["recent"]=1.into();
            info["capabilities"]["filter"]=1.into();
            if state.recovery_context.is_some() {info["capabilities"]["recovery_retry"]=1.into();}
            if request.v==8 {
                info["capabilities"]["auth_recovery"]=1.into();
                for flag in ["status_detail","recovery_reason","reconnecting_reason","playback_failure","process_uptime"] {info["capabilities"][flag]=1.into();}
                if request.detail==Some(1) {info["uptime_ms"]=crate::diagnostics::process_uptime_ms().into();}
            }
            if state.grant_present && !state.mutations_closed && state.queue.enabled && !state.queue.save_forbidden {info["capabilities"]["save"]=1.into();}
            if state.artwork.enabled {info["capabilities"]["art"]=1.into();}
            if state.queue.enabled {
                info["capabilities"]["queue"]=1.into();
                info["capabilities"]["shuffle"]=1.into();
                info["capabilities"]["repeat"]=1.into();
            }
            info
        } else {Value::Null};
        return json!({"v":7,"ok":valid.is_ok(),"accepted":false,"error":valid.err(),"info":info});
    }
    if request.command == Command::Pairing {
        let result = (|| {
            valid?;
            if request.instance_id.as_deref() != Some(state.instance.as_str())
                || request.authorization_id != Some(state.authorization.id)
            {
                return Err("stale_authorization");
            }
            if state.authorization.phase != "awaiting_user"
                || !state.authorization.cancelable
                || state.private.is_none()
            {
                return Err("pairing_unavailable");
            }
            let pair = state.private.as_ref().unwrap();
            Ok(
                json!({"instance_id":state.instance,"authorization_id":state.authorization.id,
                "verification_uri":pair.uri,"user_code":pair.code.as_str(),"remaining_ms":state.authorization.remaining_ms}),
            )
        })();
        return json!({"v":7,"ok":result.is_ok(),"accepted":false,"error":result.as_ref().err(),"pairing":result.ok()});
    }
    let result = (|| {
        valid?;
        if state.mutations_closed {
            return Err("busy");
        }
        if request.command == Command::CancelAuthorization {
            if request.instance_id.as_deref() != Some(state.instance.as_str())
                || request.authorization_id != Some(state.authorization.id)
            {
                return Err("stale_authorization");
            }
            if !state.authorization.cancelable {
                return Err("authorization_not_cancelable");
            }
            cancel.send_replace(Some(state.authorization.id));
            state.private = None;
            state.authorization.phone_url.clear();
            state.authorization.remaining_ms = 0;
            state.authorization.cancelable = false;
            return Ok(true);
        }
        if request.command == Command::RecoveryRetry {
            if request.instance_id.as_deref() != Some(state.instance.as_str()) {
                return Err("stale_instance");
            }
            // Only while signing in from the saved grant; restore/logout/catalog work is never cut short.
            let context = state.recovery_context.as_ref()
                .filter(|c| state.phase == "recovering" && !state.grant_present && !c.logout()).ok_or("not_recovering")?;
            return Ok(context.retry_now());
        }
        if state.work == WorkKind::Recovery {
            if request.instance_id.as_deref() != Some(state.instance.as_str()) {
                return Err("stale_instance");
            }
            if !matches!(request.command, Command::Pause | Command::Resume | Command::Stop | Command::Logout) {
                return Err("busy");
            }
            let context = state.recovery_context.as_ref().ok_or("recovery_required")?;
            // STATUS may already expose the replacement Load generation. Both
            // identities refer to this one retained intent, within this instance.
            let saved_generation=context.resume.lock().unwrap_or_else(|e|e.into_inner()).saved.as_ref().map(|s|s.view.generation);
            if request.generation != Some(state.playback.generation)
                && !(matches!(request.command,Command::Pause|Command::Resume|Command::Stop) && request.generation.is_some() && request.generation==saved_generation) {
                return Err("stale_playback");
            }
            if matches!(request.command,Command::Pause|Command::Resume) {
                let changed=context.set_resume_paused(request.command==Command::Pause)?;
                state.playback.phase=if request.command==Command::Pause {"paused"}else{"playing"};
                return Ok(changed);
            }
            return if request.command == Command::Logout {
                Ok(context.request_logout())
            } else {
                let pending=context.resume_pending();context.request_stop();
                let no_player=state.playback_handle.is_none();
                if no_player {
                    state.playback=PlaybackView{phase:"stopped",generation:state.playback.generation,..Default::default()};
                    state.queue.reset();state.last_active=None;state.reconnecting=false;state.load_queued=false;
                    state.busy=false;
                }
                Ok(pending || no_player || state.playback.sink_running || state.playback.control_pending)
            };
        }
        if state.generation_exhausted
            || state.generation == u64::MAX
            || job_limit_reached(state.jobs, crate::service_config::persistent())
        {
            return Err("operation_limit");
        }
        if request.command==Command::Seek {return lyrics_seek::admit_seek(&request,&mut state,jobs);}
        if matches!(request.command,Command::Save|Command::Shuffle|Command::Repeat) {
            return queue_actor::setting(&request,&mut state,jobs);
        }
        if matches!(request.command,Command::Next|Command::Previous) {
            return queue_actor::admit(&request,&mut state,jobs);
        }
        if matches!(
            request.command,
            Command::Pause | Command::Resume | Command::Stop | Command::Logout
        ) {
            if request.instance_id.as_deref() != Some(state.instance.as_str()) {
                return Err("stale_instance");
            }
            if request.generation != Some(state.playback.generation) {
                return Err("stale_playback");
            }
            if !state.grant_present && !(request.command==Command::Logout && state.refused_grant) {
                return Err(if state.enrollment_allowed {
                    "setup_required"
                } else {
                    "recovery_required"
                });
            }
            if matches!(
                state.work,
                WorkKind::Restore | WorkKind::Auth | WorkKind::Vault | WorkKind::Logout
            ) || state.control_queued
                || (state.playback.control_pending
                     && !(state.work==WorkKind::Seek && matches!(request.command,Command::Stop|Command::Logout)))
            {
                return Err("busy");
            }
            if request.command != Command::Logout && !state.playback_enabled {
                return Err("playback_unqualified");
            }
            if request.command != Command::Logout && state.playback.failed
                && !(request.command==Command::Stop && state.work==WorkKind::Select) {
                return Err("playback_failed");
            }
            if request.command == Command::Stop && state.work == WorkKind::Catalog
                && matches!(state.playback.phase,"idle"|"stopped") && !state.playback.load_pending && !state.queue.enabled {
                return Ok(false);
            }
            let kind = match request.command {
                Command::Pause
                    if state.playback.phase == "playing" && !state.playback.load_pending =>
                {
                    ControlKind::Pause
                }
                Command::Resume
                    if state.playback.phase == "paused" && !state.playback.load_pending =>
                {
                    ControlKind::Resume
                }
                Command::Stop
                    if state.work == WorkKind::Select
                        || (state.queue.enabled && state.playback.phase=="stopped")
                        || state.load_queued
                        || state.playback.load_pending
                        || matches!(
                            state.playback.phase,
                            "loading" | "playing" | "paused" | "ended"
                        ) =>
                {
                    ControlKind::Stop
                }
                Command::Logout => ControlKind::Logout,
                _ => return Err("playback_state"),
            };
            playback_controls
                .try_send(Control {
                    kind,
                    generation: state.playback.generation,
                })
                .map_err(|_| "busy")?;
            if matches!(kind, ControlKind::Logout) {
                if let Some(context) = &state.recovery_context {
                    context.request_logout();
                    #[cfg(any(test, feature = "qualification"))]
                    context.fixture_logout_cutover();
                }
            }
            if matches!(kind,ControlKind::Stop|ControlKind::Logout) {
                state.last_active=None;if let Some(c)=&state.recovery_context {c.request_stop();}
            }
            state.queue.user_action();
            state.control_queued = true;
            state.jobs = state.jobs.saturating_add(1);
            return Ok(true);
        }
        if state.busy {
            return Err("busy");
        }
        if request.command == Command::Authorize {
            if request.instance_id.as_deref() != Some(state.instance.as_str()) {
                return Err("stale_instance");
            }
            if state.grant_present || !state.enrollment_allowed {
                return Err("recovery_required");
            }
            let id = state.next_attempt.checked_add(1).ok_or("operation_limit")?;
            jobs.try_send(Job::Authorize(id)).map_err(|_| "busy")?;
            state.next_attempt = id;
            state.authorization.id = id;
            cancel.send_replace(None);
            state.clear();
            state.playback_handle = None;
            state.playback = PlaybackView::default();
            state.auth_phase("requesting_code", true);
            state.authorization.cancelable = true;
        } else {
            if !state.grant_present {
                return Err("setup_required");
            }
            let catalog_root = match request.command {
                Command::Search => Some(catalog::paging::Root::Search(request.query.as_ref().unwrap().clone())),
                Command::SavedTracks => Some(catalog::paging::Root::Collection),
                _ => None,
            };
            let job = match request.command {
                Command::Search | Command::SavedTracks if state.paging_enabled => {
                    let root=catalog_root.as_ref().unwrap().clone();
                    let offset=request.offset.unwrap_or(0);
                    let previous_generation=if request.generation.is_some() {
                        if request.instance_id.as_deref()!=Some(state.instance.as_str()){return Err("stale_instance");}
                        if request.generation!=Some(state.generation) || !state.paging_qualified
                            || state.paging_root.as_ref()!=Some(&root) || state.error.is_some() {
                            return Err("stale_catalog");
                        }
                        if !(state.offset.checked_add(catalog::ROWS as u32)==Some(offset) || state.offset.checked_sub(catalog::ROWS as u32)==Some(offset)) {
                            return Err("invalid_page");
                        }
                        if offset>state.offset && !state.has_more{return Err("catalog_terminal");}
                        request.generation
                    } else { None };
                    Job::Page(CatalogJob{root,offset,previous_generation,
                        generation:state.generation.checked_add(1).ok_or("operation_limit")?,instance:state.instance.clone()})
                }
                Command::Search if request.generation.is_none() => Job::Search(request.query.unwrap()),
                Command::SavedTracks if request.generation.is_none() => Job::Collection,
                Command::LibraryPlaylists | Command::LibraryAlbums | Command::SearchCategories | Command::LibraryFilter | Command::LibraryRecent | Command::LibraryOpen
                | Command::LibraryNext | Command::LibraryPrevious | Command::LibraryBack => {
                    use catalog::library_browser::Action;
                    if request.instance_id.as_deref()!=Some(state.instance.as_str()) {return Err("stale_instance");}
                    if request.generation!=Some(state.generation) {return Err("stale_catalog");}
                    let action=match request.command {
                        Command::LibraryPlaylists=>Action::Playlists,
                        Command::LibraryAlbums=>Action::Albums,
                        Command::SearchCategories=>Action::Search(request.query.unwrap()),
                        Command::LibraryFilter=>Action::Filter(request.root.unwrap(),request.query.unwrap()),
                        Command::LibraryRecent=>Action::Recent,
                        _=>{
                            let view=state.library.as_ref().ok_or("library_unavailable")?;
                            match request.command {
                                Command::LibraryOpen if view.is_container()
                                    && request.index.is_some_and(|i|(i as usize)<view.entries.len())=>Action::Open(request.index.unwrap()),
                                Command::LibraryNext if state.has_more=>Action::Next,
                                Command::LibraryPrevious if view.can_previous=>Action::Previous,
                                Command::LibraryBack if view.can_back=>Action::Back,
                                _=>return Err("invalid_page"),
                            }
                        }
                    };
                    Job::Library(LibraryJob {action,instance:state.instance.clone(),generation:state.generation.checked_add(1).ok_or("operation_limit")?})
                }
                Command::LibraryProbe => {
                    if std::env::var_os("DISC_LIBRARY_PROBE").as_deref() != Some(std::ffi::OsStr::new("1")) {
                        return Err("probe_disabled");
                    }
                    if request.instance_id.as_deref() != Some(state.instance.as_str()) { return Err("stale_instance"); }
                    if request.generation != Some(state.generation) { return Err("stale_catalog"); }
                    if state.playback.failed || state.playback.control_pending || state.playback.load_pending
                        || !matches!(state.playback.phase, "idle" | "stopped") { return Err("playback_busy"); }
                    Job::LibraryProbe { instance: state.instance.clone(), generation: state.generation }
                }
                Command::Search | Command::SavedTracks => return Err("invalid_page"),
                Command::Select => {
                    if !state.playback_enabled {
                        return Err("playback_unqualified");
                    }
                    if state.control_queued || (!state.playback.failed && (
                        state.playback.control_pending || state.playback.load_pending
                        || !(matches!(state.playback.phase, "idle" | "stopped")
                            ||(state.queue.enabled&&matches!(state.playback.phase,"playing"|"paused")))))
                    {
                        return Err("playback_busy");
                    }
                    if request.generation != Some(state.generation) || state.error.is_some() {
                        return Err("stale_selection");
                    }
                    let index = request.index.unwrap();
                    if state.library.as_ref().is_some_and(|v|v.is_container()) {return Err("stale_selection");}
                    let uri = state.tracks.get(index as usize).ok_or("stale_selection")?.uri.clone();
                    Job::Select(uri, index)
                }
                _ => return Err("invalid_parameters"),
            };
            let navigating_library = matches!(job, Job::Library(_));
            jobs.try_send(job).map_err(|_| "busy")?;
            state.queue.user_action();
            state.busy = true;
            state.error = None;
            if request.command == Command::Select {
                // Only an admitted selection supersedes the resume intent.
                state.queue.select_admitted();
                state.last_active = None;
                let pair = state.tracks[request.index.unwrap() as usize].art;
                let generation = state.playback.generation;
                state.artwork.selected(pair, generation);
                state.load_queued = true;
                state.work = WorkKind::Select;
            } else {
                state.work = WorkKind::Catalog;
                if let Some(root) = catalog_root {
                    state.clear();
                    if state.paging_enabled {
                        state.paging_root = Some(root);
                    }
                    state.phase = if request.command == Command::Search { "searching" } else { "library_loading" };
                } else if navigating_library {
                    // Preserve the last window while busy/error, but invalidate old commands immediately.
                    state.generation += 1; // Checked before queue admission above.
                    let generation = state.generation;
                    state.artwork.navigate(generation);
                    state.paging_qualified = false;
                    state.native_next_link_body_validated = false;
                    state.paging_root = None;
                    state.catalog_geometry = None;
                    state.phase = "library_loading";
                }
            }
        }
        state.jobs = state.jobs.saturating_add(1);
        Ok(true)
    })();
    reply(&mut state, result)
}
#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Incoming { Request(Request), Art(catalog::artwork::Request), Invalid(Value) }
// Polls deserialize straight into Request, avoiding untagged Content buffering.
// Malformed requests retain the existing fallback and refusal envelopes.
pub(super) fn parse_incoming(bytes:&[u8])->serde_json::Result<Incoming> {
    if let Ok(request)=serde_json::from_slice::<Request>(bytes) {return Ok(Incoming::Request(request));}
    if let Ok(request)=serde_json::from_slice::<catalog::artwork::Request>(bytes) {return Ok(Incoming::Art(request));}
    serde_json::from_slice(bytes)
}
pub(super) async fn request_line(stream:&mut UnixStream)->std::io::Result<Zeroizing<Vec<u8>>> {
    let mut bytes=Zeroizing::new(Vec::with_capacity(512));
    let mut block=Zeroizing::new([0u8;512]);
    loop {
        let room=512-bytes.len();
        if room==0 {return Err(std::io::ErrorKind::InvalidData.into());}
        let n=stream.read(&mut block[..room]).await?;
        if n==0 {return Err(std::io::ErrorKind::UnexpectedEof.into());}
        if let Some(end)=block[..n].iter().position(|b|*b==b'\n') {
            bytes.extend_from_slice(&block[..end]);return Ok(bytes);
        }
        bytes.extend_from_slice(&block[..n]);
    }
}
const NORMAL_HANDLERS: usize = 4;
const EXCHANGE_LIMIT: Duration = Duration::from_millis(750);
const OVERFLOW_READ_LIMIT: Duration = Duration::from_millis(100);

// Four unfinished requests used to make the next UI command disappear.
// Allow one more exchange with a short read window. Never queue commands
// in the service or allocate an unbounded task per connection.
pub(super) fn admit_client(
    handlers: &mut tokio::task::JoinSet<()>,
    stream: UnixStream,
    state: &Shared,
    jobs: &mpsc::Sender<Job>,
    controls: &mpsc::Sender<Control>,
    cancel: &watch::Sender<Option<u64>>,
    counts: &Counters,
) {
    if handlers.len() > NORMAL_HANDLERS {
        return;
    }
    let overflow = handlers.len() == NORMAL_HANDLERS;
    handlers.spawn(handle(
        stream, state.clone(), jobs.clone(), controls.clone(), cancel.clone(), counts.clone(), overflow,
    ));
}

async fn write_snapshot(stream: &mut UnixStream, encoded: serde_json::Result<Vec<u8>>) {
    if let Ok(encoded) = encoded {
        let mut encoded = Zeroizing::new(encoded);
        if encoded.len() <= catalog::RESPONSE_MAX {
            encoded.push(b'\n');
            let _ = stream.write_all(&encoded).await;
        }
    }
}

pub(super) async fn handle(
    mut stream: UnixStream,
    state: Shared,
    jobs: mpsc::Sender<Job>,
    playback_controls: mpsc::Sender<Control>,
    cancel: watch::Sender<Option<u64>>,
    counts: Counters,
    overflow: bool,
) {
    if !peer(&stream) {
        return;
    }
    let exchange = async {
        let line = request_line(&mut stream);
        let bytes = if overflow {
            let Ok(result) = tokio::time::timeout(OVERFLOW_READ_LIMIT, line).await else { return };
            result
        } else {
            line.await
        };
        let Ok(bytes) = bytes else { return };
        let (mut response, version) = match parse_incoming(&bytes) {
            Ok(Incoming::Request(request)) => {
                let version=request.v;
                if request.command==Command::Status {
                    write_snapshot(&mut stream, serde_json::to_vec(&status_reply(request, &state, &counts))).await;
                    return;
                }
                let response=dispatch(request, &state, &jobs, &playback_controls, &cancel, &counts);
                (response,version as u64)
            },
            Ok(Incoming::Art(request)) => {
                write_snapshot(&mut stream, artwork_reply(request, &state).encode()).await;
                return;
            }
            parsed => {
                let value=match parsed {Ok(Incoming::Invalid(value))=>value,_=>Value::Null};
                let version=value.get("v").and_then(Value::as_u64).unwrap_or(7);
                let response=match value.get("command").and_then(Value::as_str) {
                    Some("art_get"|"art_cancel") => {
                        let version = if version == 8 { 8 } else { 7 };
                        let error = catalog::artwork::envelope(version, Err("invalid_request"));
                        write_snapshot(&mut stream, error.encode()).await;
                        return;
                    }
                    Some("completion")=>completion_reply(Err("invalid_request")),
                    Some("catalog_geometry")=>json!({"v":7,"ok":false,"accepted":false,"error":"invalid_request","catalog_geometry":null}),
                    Some("track_durations")=>json!({"v":7,"ok":false,"accepted":false,"error":"invalid_request","track_durations":null}),
                    _=>reply(&mut state.lock().unwrap_or_else(|e|e.into_inner()),Err("invalid_request")),
                };
                (response,version)
            },
        };
        if version==8 { response["v"]=8.into(); }
        let encoded = serde_json::to_vec(&response);
        // Value owns a temporary private code copy; erase it even on serialization/write failure.
        if let Some(Value::String(code)) = response.pointer_mut("/pairing/user_code") {
            code.zeroize();
        }
        let Ok(mut encoded) = encoded.map(Zeroizing::new) else {
            return;
        };
        if encoded.len() > catalog::RESPONSE_MAX {
            return;
        }
        encoded.push(b'\n');
        let _ = stream.write_all(&encoded).await;
    };
    let _ = tokio::time::timeout(EXCHANGE_LIMIT, exchange).await;
}
