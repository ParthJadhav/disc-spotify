//! v7 private enrollment actor with a retained player and independently owned catalog state.
use crate::{
    Cancellation, Failure, Flags, OwnedSession, Result, account, authenticate_named, catalog, flow,
    host_only, memory_session, playback,
    resident_player::{CompletionView, PlaybackHandle, PlaybackView, ResidentPlayer},
    catalog_socket::{SocketOwner, peer},
    vault::{Commit, Payload, Vault, VaultError},
};
use librespot_core::{authentication::Credentials, config::SessionConfig, http_client::HttpClient};
use librespot_protocol::authentication::AuthenticationType;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::{mpsc, watch},
    time::Instant,
};
use zeroize::{Zeroize, Zeroizing};

#[path = "session_recovery.rs"]
mod session_recovery;
use session_recovery as epoch_recovery;
#[path = "recovery_fixtures.rs"]
mod recovery_fixtures;
#[path = "paging_fixtures.rs"]
mod paging_fixtures;

#[path="queue_actor.rs"]
mod queue_actor;
#[path="lyrics_seek.rs"]
mod lyrics_seek;

use crate::protocol::CLIENT_ID as CLIENT;
const MAX_JOBS: u32 = 1000;
type Shared = Arc<Mutex<State>>;
type Counters = Arc<Mutex<Stats>>;

#[derive(Clone,Serialize)]
struct Row {
    #[serde(skip)]
    art: catalog::artwork::ImagePair,
    uri: String,
    title: String,
    artist: String,
    #[serde(skip_serializing)]
    duration_ms: Option<u32>,
}
impl From<catalog::CatalogRow> for Row {
    fn from(row: catalog::CatalogRow) -> Self {
        Self {
            uri: row.uri,
            art: row.art,
            title: row.title,
            artist: row.artist,
            duration_ms: row.duration_ms,
        }
    }
}
struct PrivatePair {
    code: Zeroizing<String>,
    uri: String,
    deadline: Instant,
}
#[derive(Clone,Serialize)]
struct Authorization {
    id: u64,
    phase: &'static str,
    phone_url: String,
    remaining_ms: u64,
    cancelable: bool,
    step: &'static str,
}
#[derive(Serialize)]
struct State {
    #[serde(skip)]
    lyrics: catalog::lyrics::Engine,
    #[serde(skip)]
    seek_target: Option<(u64,u32)>,
    #[serde(skip)]
    queue:queue_actor::QueueState,
    #[serde(skip)]
    recent: Vec<catalog::CatalogRow>,
    #[serde(skip)]
    artwork: catalog::artwork::Engine,
    #[serde(skip)]
    library_art: Vec<catalog::artwork::ImagePair>,
    #[serde(skip)]
    context_art: catalog::artwork::ImagePair,
    grant_present: bool,
    authorization: Authorization,
    phase: &'static str,
    busy: bool,
    generation: u64,
    query: String,
    offset: u32,
    tracks: Vec<Row>,
    has_more: bool,
    error: Option<&'static str>,
    load_queued: bool,
    paging_qualified: bool,
    native_next_link_body_validated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    library: Option<catalog::library_browser::View>,
    #[serde(skip)]
    paging_root: Option<catalog::paging::Root>,
    #[serde(skip)]
    catalog_geometry: Option<catalog::paging::RootGeometry>,
    #[serde(skip)]
    paging_enabled: bool,
    playback: PlaybackView,
    #[serde(skip)]
    last_active: Option<(PlaybackView, queue_actor::QueueState)>,
    #[serde(skip)]
    first_failed: Option<Instant>,
    #[serde(skip_serializing_if="std::ops::Not::not")]
    reconnecting: bool,
    #[serde(skip_serializing_if="Option::is_none")]
    recovery: Option<epoch_recovery::Hint>,
    #[serde(skip)]
    playback_handle: Option<PlaybackHandle>,
    #[serde(skip)]
    playback_enabled: bool,
    #[serde(skip)]
    work: WorkKind,
    #[serde(skip)]
    control_queued: bool,
    #[serde(skip)]
    instance: String,
    #[serde(skip)]
    active_session: Option<librespot_core::Session>,
    #[serde(skip)]
    recovery_context: Option<Arc<epoch_recovery::Context>>,
    #[serde(skip)]
    mutations_closed: bool,
    #[serde(skip)]
    private: Option<PrivatePair>,
    #[serde(skip)]
    jobs: u32,
    #[serde(skip)]
    generation_exhausted: bool,
    #[serde(skip)]
    next_attempt: u64,
    #[serde(skip)]
    enrollment_allowed: bool,
    #[serde(skip)]
    refused_grant: bool,
}
impl State {
    fn new(instance: String, generation: u64) -> Self {
        Self {
            lyrics:Default::default(),seek_target:None,
            queue:queue_actor::QueueState::new(),
            recent: Vec::new(),
            artwork: catalog::artwork::Engine::new(std::env::var("DISC_SPOTIFY_ART").as_deref()==Ok("1")),
            library_art: Vec::new(),context_art: Default::default(),
            grant_present: false,
            authorization: Authorization {
                id: 0,
                phase: "idle",
                phone_url: String::new(),
                remaining_ms: 0,
                cancelable: false,
                step: "playback",
            },
            phase: "restoring",
            busy: true,
            generation,
            query: String::new(),
            offset: 0,
            tracks: Vec::new(),
            has_more: false,
            error: None,
            load_queued: false,
            paging_qualified: false,
            native_next_link_body_validated: false,
            library: None,
            paging_root: None,
            catalog_geometry: None,
            paging_enabled: false,
            playback: PlaybackView::default(),last_active:None,first_failed:None,reconnecting:false,recovery:None,
            playback_handle: None,
            playback_enabled: false,
            work: WorkKind::Restore,
            control_queued: false,
            instance,
            active_session: None,
            recovery_context: None,
            mutations_closed: false,
            private: None,
            jobs: 0,
            generation_exhausted: false,
            next_attempt: 0,
            enrollment_allowed: false,
            refused_grant: false,
        }
    }
    fn clear(&mut self) {
        self.library = None;
        self.library_art.clear();self.context_art=Default::default();
        self.tracks.clear();
        self.query.clear();
        self.has_more = false;
        self.offset = 0;
        self.paging_qualified = false;
        self.native_next_link_body_validated = false;
        self.catalog_geometry = None;
        self.paging_root = None;
        self.load_queued = false;
        if let Some(next) = self.generation.checked_add(1) {
            self.generation = next;
            self.artwork.navigate(next);
        } else {
            self.generation_exhausted = true;
        }
    }
    fn fence_shutdown(&mut self) {
        self.lyrics.reset();self.seek_target=None;
        self.queue.session_reset();
        self.recent.clear();
        // Dispatch holds this same mutex until both queue admission and Logout
        // intent recording are complete. Reads remain available while owners join.
        self.mutations_closed = true;
        if let Some(c)=&self.recovery_context {
            if *c.global_stop.borrow() || (!c.invalidating() && !c.retry()) {c.request_stop();}
        }
        self.reconnecting=false;self.last_active=None;
        self.native_next_link_body_validated = false;
        self.catalog_geometry = None;
        self.active_session = None;
        self.artwork.reset();
        self.enrollment_allowed = false;
        self.private = None;
        self.authorization.phone_url.clear();
        self.authorization.remaining_ms = 0;
        self.authorization.cancelable = false;
    }
    fn auth_phase(&mut self, phase: &'static str, busy: bool) {
        self.native_next_link_body_validated = false;
        self.catalog_geometry = None;
        self.private = None;
        self.authorization.phone_url.clear();
        self.authorization.remaining_ms = 0;
        self.authorization.phase = phase;
        self.authorization.cancelable = false;
        self.phase = phase;
        self.busy = busy;
        self.work = if busy {
            if phase == "saving" {
                WorkKind::Vault
            } else {
                WorkKind::Auth
            }
        } else {
            WorkKind::None
        };
        self.error = None;
    }
    fn playback_failed_with(&mut self,error:&Failure) {
        let reason=error.playback_reason();
        if let Some(handle)=&self.playback_handle {handle.failure_reason(reason);}
        self.playback_failed();
        if self.playback.failure.is_none(){self.playback.failure=Some(reason);}
    }
    fn playback_failed(&mut self) {
        self.queue.failed("playback_failed");
        if let Some(handle)=&self.playback_handle {
            handle.latch_failure();
            if let Ok(view)=handle.snapshot() {self.playback=view;}
        }
        self.playback.phase="failed";self.playback.failed=true;
        // A failure is not a sink stop or a command completion. Retain the
        // observed (or last known) ownership flags and any queued Control.
    }
    fn refresh(&mut self) {
        self.reconnecting=self.recovery_context.as_ref().is_some_and(|c|c.resume_pending());
        self.recovery=self.recovery_context.as_ref().filter(|_|self.phase=="recovering"&&!self.grant_present&&!self.mutations_closed).map(|c|c.hint());
        let uri=self.playback_handle.as_ref().and_then(|h|h.current_track().ok());
        if self.active_session.as_ref().is_none_or(|s|s.is_invalid()) || self.mutations_closed {self.lyrics.reset();}
        else {self.lyrics.retain(uri.as_deref());}
        if self.generation_exhausted {
            self.native_next_link_body_validated = false;
            self.catalog_geometry = None;
            self.phase = "error";
            self.error = Some("operation_limit");
            self.enrollment_allowed = false;
        }
        if let Some(handle) = &self.playback_handle {
            match handle.snapshot() {
                Ok(view) => {
                    self.playback = view;
                },
                Err(_) => self.playback.failed = true,
            }
            if self.playback.failed && self.work != WorkKind::Recovery {
                handle.latch_failure();
                if let Ok(view)=handle.snapshot() {self.playback=view;}
                self.playback.phase="failed";self.playback.failed=true;
                // Keep observed output/pending ownership. Auth and catalog survive.
            }
        } else if !self.playback.failed {
            self.playback.control_pending = false;
        }
        if queue_actor::resumable(self,self.playback).is_some() {
            self.first_failed=None;
            if let Some((view,queue))=&mut self.last_active {
                if view.generation!=self.playback.generation || !queue.same_resume_state(&self.queue) {*queue=self.queue.clone();}
                *view=self.playback;
            } else {self.last_active=Some((self.playback,self.queue.clone()));}
        } else if self.playback.failed {
            let first=self.first_failed.get_or_insert_with(Instant::now);
            if first.elapsed()>Duration::from_secs(5) {self.last_active=None;}
        } else {self.last_active=None;self.first_failed=None;}
        if self.playback.failed && !self.active_session.as_ref().is_some_and(|s|s.is_invalid()) && self.work!=WorkKind::Recovery {self.queue.failed("playback_failed");}
        if self.reconnecting {
            if let Some(c)=&self.recovery_context {
                if let Some(saved)=&c.resume.lock().unwrap_or_else(|e|e.into_inner()).saved {self.playback.phase=saved.view.phase;}
            }
        }
        self.playback.control_pending |= self.control_queued;
        self.authorization.remaining_ms = self.private.as_ref().map_or(0, |pair| {
            pair.deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(240000) as u64
        });
        if self.authorization.remaining_ms == 0 {
            self.private = None;
            self.authorization.phone_url.clear();
            if self.authorization.phase == "awaiting_user" {
                self.authorization.cancelable = false;
            }
        }
    }
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Command {
    Status,
    Info,
    Completion,
    QueueStatus,
    Save,
    Shuffle,
    Seek,
    Lyrics,
    Repeat,
    Next,
    Previous,
    TrackDurations,
    CatalogGeometry,
    LibraryProbe,
    LibraryPlaylists,
    LibraryAlbums,
    SearchCategories,
    LibraryFilter,
    LibraryRecent,
    LibraryOpen,
    LibraryNext,
    LibraryPrevious,
    LibraryBack,
    Search,
    SavedTracks,
    Select,
    Pause,
    Resume,
    Stop,
    Logout,
    Authorize,
    Pairing,
    CancelAuthorization,
    RecoveryRetry,
}
fn non_null<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    v: u8,
    command: Command,
    #[serde(default, deserialize_with = "non_null")]
    query: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    root: Option<catalog::library_browser::FilterRoot>,
    #[serde(default, deserialize_with = "non_null")]
    offset: Option<u32>,
    #[serde(default, deserialize_with = "non_null")]
    index: Option<u8>,
    #[serde(default, deserialize_with = "non_null")]
    generation: Option<u64>,
    #[serde(default, deserialize_with = "non_null")]
    instance_id: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    authorization_id: Option<u64>,
    #[serde(default, deserialize_with = "non_null")]
    saved: Option<bool>,
    #[serde(default, deserialize_with = "non_null")]
    on: Option<bool>,
    #[serde(default, deserialize_with = "non_null")]
    mode: Option<queue_actor::model::Repeat>,
    #[serde(default, deserialize_with = "non_null")]
    position_ms: Option<u32>,
    #[serde(default, deserialize_with = "non_null")]
    auth_reason: Option<u8>,
    #[serde(default, deserialize_with = "non_null")]
    detail: Option<u8>,
}
impl Request {
    fn validate(&self) -> std::result::Result<(), &'static str> {
        if !matches!(self.v,7|8) {
            return Err("unsupported_version");
        }
        if self.detail.is_some() && (self.v!=8 || !matches!(self.command,Command::Status|Command::Info) || self.detail!=Some(1)) {
            return Err("invalid_parameters");
        }
        if self.auth_reason.is_some() && (self.v!=8 || self.command!=Command::Status || self.auth_reason!=Some(1)) {
            return Err("invalid_parameters");
        }
        if self.command!=Command::Seek && self.position_ms.is_some(){return Err("invalid_parameters");}
        if self.command != Command::LibraryFilter && self.root.is_some() {return Err("invalid_parameters");}
        let setting = matches!(self.command, Command::Save|Command::Shuffle|Command::Repeat);
        if !setting && (self.saved.is_some() || self.on.is_some() || self.mode.is_some()) {
            return Err("invalid_parameters");
        }
        let no_catalog = self.query.is_none()
            && self.offset.is_none()
            && self.index.is_none()
            && self.generation.is_none();
        let no_auth = self.instance_id.is_none() && self.authorization_id.is_none();
        let instance = self.instance_id.as_ref().is_some_and(|id| {
            id.len() == 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
        match self.command {
            Command::Lyrics | Command::Seek
                if self.v==8 && instance && self.authorization_id.is_none() && self.query.is_none()
                    && self.index.is_none() && self.generation.is_some_and(|g|g>0)
                    && if self.command==Command::Lyrics {self.offset.is_some_and(|o|o<=512)}
                       else {self.offset.is_none() && self.position_ms.is_some()} => Ok(()),
            Command::Save | Command::Shuffle | Command::Repeat
                if instance && self.authorization_id.is_none() && self.query.is_none()
                    && self.offset.is_none() && self.index.is_none() && self.generation.is_some_and(|g|g>0)
                    && match self.command {
                        Command::Save => self.saved.is_some() && self.on.is_none() && self.mode.is_none(),
                        Command::Shuffle => self.on.is_some() && self.saved.is_none() && self.mode.is_none(),
                        _ => self.mode.is_some() && self.saved.is_none() && self.on.is_none(),
                    } => Ok(()),
            Command::Status | Command::Info | Command::Completion | Command::QueueStatus if no_catalog && no_auth => Ok(()),
            Command::RecoveryRetry if self.v==8 && no_catalog && instance && self.authorization_id.is_none() => Ok(()),
            Command::LibraryFilter
                if self.v == 8 && self.root.is_some() && instance && self.authorization_id.is_none()
                    && self.offset.is_none() && self.index.is_none() && self.generation.is_some()
                    && self.query.as_deref().is_some_and(catalog::library_browser::valid_filter_query) => Ok(()),
            Command::SearchCategories
                if instance && self.authorization_id.is_none() && self.offset.is_none()
                    && self.index.is_none() && self.generation.is_some()
                    && self.query.as_deref().is_some_and(|q| !q.trim().is_empty() && q.len() <= 96 && !q.chars().any(char::is_control)) => Ok(()),
            Command::LibraryPlaylists | Command::LibraryAlbums | Command::LibraryRecent | Command::LibraryNext
            | Command::LibraryPrevious | Command::LibraryBack
                if instance && self.authorization_id.is_none() && self.query.is_none()
                    && self.offset.is_none() && self.index.is_none() && self.generation.is_some() => Ok(()),
            Command::LibraryOpen
                if instance && self.authorization_id.is_none() && self.query.is_none()
                    && self.offset.is_none() && self.index.is_some_and(|i|(i as usize)<catalog::ROWS) && self.generation.is_some() => Ok(()),
            Command::LibraryProbe
                if instance && self.authorization_id.is_none() && self.query.is_none()
                    && self.offset.is_none() && self.index.is_none() && self.generation.is_some() => Ok(()),
            Command::TrackDurations | Command::CatalogGeometry
                if instance && self.authorization_id.is_none() && self.query.is_none()
                    && self.index.is_none() && self.generation.is_some()
                    && self.offset.is_some_and(|offset| offset % 5 == 0) => Ok(()),
            Command::Authorize if no_catalog && instance && self.authorization_id.is_none() => {
                Ok(())
            }
            Command::Pairing | Command::CancelAuthorization
                if no_catalog && instance && self.authorization_id.is_some_and(|id| id > 0) =>
            {
                Ok(())
            }
            Command::Search
                if self.authorization_id.is_none()
                    && self.query.as_deref().is_some_and(|q| {
                        !q.trim().is_empty() && q.len() <= 96 && !q.chars().any(char::is_control)
                    })
                    && self.index.is_none() =>
            {
                if no_auth && self.generation.is_none() && self.offset.unwrap_or(0) == 0 {
                    Ok(())
                } else if instance && self.generation.is_some() && self.offset.is_some_and(|offset|offset%catalog::ROWS as u32==0) {
                    Ok(())
                } else {
                    Err("invalid_page")
                }
            }
            Command::SavedTracks
                if self.authorization_id.is_none()
                    && self.query.is_none()
                    && self.index.is_none() =>
            {
                if no_auth && self.generation.is_none() && self.offset.unwrap_or(0) == 0 {
                    Ok(())
                } else if instance && self.generation.is_some() && self.offset.is_some_and(|offset|offset%catalog::ROWS as u32==0) {
                    Ok(())
                } else {
                    Err("invalid_page")
                }
            }
            Command::Select
                if no_auth
                    && self.query.is_none()
                    && self.offset.is_none()
                    && self.index.is_some_and(|i| (i as usize) < catalog::ROWS)
                    && self.generation.is_some() =>
            {
                Ok(())
            }
            Command::Pause | Command::Resume | Command::Stop | Command::Logout | Command::Next | Command::Previous
                if instance
                    && self.authorization_id.is_none()
                    && self.query.is_none()
                    && self.offset.is_none()
                    && self.index.is_none()
                    && self.generation.is_some() =>
            {
                Ok(())
            }
            _ => Err("invalid_parameters"),
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum WorkKind {
    Seek,
    None,
    Restore,
    Recovery,
    Auth,
    Vault,
    Catalog,
    Select,
    Logout,
}
#[derive(Clone, Copy)]
enum ControlKind {
    Pause,
    Resume,
    Stop,
    Logout,
}
#[derive(Clone, Copy)]
struct Control {
    kind: ControlKind,
    generation: u64,
}
enum Operation<T> {
    Complete(T),
    Stopped,
    Logout,
}
enum Job {
    Seek,
    Authorize(u64),
    Search(String),
    Collection,
    LibraryProbe { instance: String, generation: u64 },
    Library(LibraryJob),
    Page(CatalogJob),
    Select(String, u8),
    QueueStep(queue_actor::model::Ticket),
    Save { generation:u64, uri:String, saved:bool },
    Pause,
    Resume,
    Stop,
    Logout,
}
struct LibraryJob {
    action: catalog::library_browser::Action,
    instance: String,
    generation: u64,
}
fn library_result_current(status: &State, library: &LibraryJob) -> Result<()> {
    if status.mutations_closed || status.instance != library.instance || status.generation != library.generation {
        return Err(Failure::new("library_stale", 9));
    }
    Ok(())
}
struct CatalogJob {
    root: catalog::paging::Root,
    offset: u32,
    previous_generation: Option<u64>,
    generation: u64,
    instance: String,
}
#[derive(Default)]
struct Stats {
    checks: u32,
    authorize_requests: u32,
    poll_requests: u32,
    slow_downs: u32,
    cancellations_completed: u32,
    enrollments_completed: u32,
    restores_completed: u32,
    searches_completed: u32,
    collections_completed: u32,
    selections_completed: u32,
    selected_index: Option<u8>,
    authenticated: bool,
    vault_loaded: bool,
    vault_commit_durable: bool,
    logout_completed: bool,
    save_unconfirmed: bool,
    failed: bool,
    playback_started: bool,
    playback_join_complete: bool,
    pcm_samples_numeric: u64,
}
fn record_playback(counts: &Counters, view: &PlaybackView) {
    let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
    counts.failed |= view.failed;
    counts.playback_join_complete = view.join_complete;
    counts.pcm_samples_numeric = view.pcm_samples;
}
fn artwork_manifest(state:&mut State)->Option<Value> {
    artwork_snapshot(state).map(|snapshot|serde_json::to_value(snapshot).expect("manifest serialization"))
}
fn artwork_snapshot(state: &mut State) -> Option<catalog::artwork::Manifest> {
    if !state.artwork.enabled || !state.grant_present || state.mutations_closed
        || state.active_session.as_ref().is_none_or(|s|s.is_invalid()) {
        state.artwork.cancel();return None;
    }
    let ready=!state.busy && state.phase=="ready" && state.error.is_none();
    let rows=if !ready {Vec::new()} else if state.library.as_ref().is_some_and(|v|v.is_container()) {
        state.library_art.clone()
    } else {state.tracks.iter().map(|r|r.art).collect()};
    let p=&state.playback;
    let active=matches!(p.phase,"loading"|"playing"|"paused")&&!p.join_complete;
    Some(state.artwork.manifest_snapshot(state.generation,&rows,if ready{state.context_art}else{Default::default()},p.generation,active,p.failed))
}
fn artwork_reply(request: std::result::Result<catalog::artwork::Request,&'static str>, shared:&Shared) -> Value {
    let mut state=shared.lock().unwrap_or_else(|e|e.into_inner());state.refresh();
    let result=(|| {
        let request=request?;
        if request.instance_id!=state.instance{return Err("stale_instance");}
        if request.generation!=state.generation{return Err("stale_catalog");}
        artwork_manifest(&mut state).ok_or("art_unavailable")?;
        let session=state.active_session.clone();
        state.artwork.request(&request,session.as_ref())
    })();
    catalog::artwork::envelope(result)
}
async fn artwork_join(state:&Shared) {
    let task={state.lock().unwrap_or_else(|e|e.into_inner()).artwork.take_shutdown()};
    if let Some(task)=task {let _=task.await;}
}
#[derive(Serialize)]
struct DetailedPlayback {
    #[serde(flatten)]
    view:PlaybackView,
    #[serde(skip_serializing_if="Option::is_none")]
    failure:Option<&'static str>,
}
#[derive(Serialize)]
struct StatusSnapshot {
    grant_present: bool,
    authorization: Authorization,
    phase: &'static str,
    busy: bool,
    generation: u64,
    query: String,
    offset: u32,
    tracks: Vec<Row>,
    has_more: bool,
    error: Option<&'static str>,
    load_queued: bool,
    paging_qualified: bool,
    native_next_link_body_validated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    library: Option<catalog::library_browser::View>,
    playback: DetailedPlayback,
    #[serde(skip_serializing_if="Option::is_none")]
    reconnecting_reason: Option<crate::RecoveryReason>,
    #[serde(skip_serializing_if="std::ops::Not::not")]
    reconnecting: bool,
    #[serde(skip_serializing_if="Option::is_none")]
    recovery: Option<epoch_recovery::Hint>,
    #[serde(skip_serializing_if="Option::is_none")]
    art: Option<catalog::artwork::Manifest>,
}
#[derive(Serialize)]
struct StatusReply {
    v: u8, ok: bool, accepted: bool, error: Option<&'static str>, state: StatusSnapshot,
}
// Reason-bearing signed-out replies require explicit v8 STATUS opt-in.
fn signed_out_wire(state:&State, auth_reason:bool)->(Authorization,Option<&'static str>) {
    let mut authorization=state.authorization.clone();
    let mut error=state.error;
    if state.phase=="signed_out" {
        if authorization.id==0 {authorization.phase="idle";}
        if !auth_reason {error=None;}
    }
    (authorization,error)
}
fn status_reply(request: Request, shared: &Shared, counts: &Counters) -> StatusReply {
    let snapshot = {
        let mut state=shared.lock().unwrap_or_else(|e|e.into_inner());
        state.refresh();
        let mut count=counts.lock().unwrap_or_else(|e|e.into_inner());
        count.checks=if crate::service_config::persistent(){count.checks.saturating_add(1)}else{count.checks.saturating_add(1).min(MAX_JOBS)};
        let art=artwork_snapshot(&mut state);
        let (authorization,error)=signed_out_wire(&state,request.v==8 && request.auth_reason==Some(1) && request.validate().is_ok());
        let detail=request.v==8 && request.detail==Some(1) && request.validate().is_ok();
        StatusSnapshot {
            grant_present: state.grant_present,
            authorization,
            phase: state.phase,
            busy: state.busy,
            generation: state.generation,
            query: state.query.clone(),
            offset: state.offset,
            tracks: state.tracks.clone(),
            has_more: state.has_more,
            error,
            load_queued: state.load_queued,
            paging_qualified: state.paging_qualified,
            native_next_link_body_validated: state.native_next_link_body_validated,
            library: state.library.clone(),
            playback: DetailedPlayback {view:state.playback,failure:if detail && state.playback.failed {Some(state.playback.failure.unwrap_or("unknown"))}else{None}},
            reconnecting_reason: if detail && state.reconnecting {Some(state.recovery_context.as_ref().map_or(crate::RecoveryReason::Unknown,|c|c.reason()))}else{None},
            reconnecting: state.reconnecting,
            recovery: if detail {state.recovery_context.as_ref().filter(|_|state.recovery.is_some()).map(|c|c.detailed_hint())}else{state.recovery},
            art,
        }
    };
    let result=request.validate();
    StatusReply {v: if request.v==8 {8}else{7}, ok:result.is_ok(), accepted:false, error:result.err(), state:snapshot}
}
fn reply(state: &mut State, result: std::result::Result<bool, &'static str>) -> Value {
    state.refresh();
    let art=artwork_manifest(state);
    let mut value=json!({"v":7,"ok":result.is_ok(),"accepted":result.as_ref().is_ok_and(|v|*v),"error":result.err(),"state":state});
    let (authorization,error)=signed_out_wire(state,false);
    value["state"]["authorization"]=json!(authorization);value["state"]["error"]=json!(error);
    if let Some(art)=art {value["state"]["art"]=art;} value
}
// Opt-in v7 framing, completion schema1. No account, track or private native ID
// is projected here; default INFO/STATUS and PlaybackView remain unchanged.
fn completion_reply(result: std::result::Result<CompletionView, &'static str>) -> Value {
    let result = result.and_then(|view| {
        if view.decoder_integrity_verified || view.pcm_nonzero > view.pcm_samples
            || !matches!(view.reason, "none" | "decoder_exhausted" | "read_failure"
                | "decode_failure" | "sample_failure" | "explicit_skip" | "sink_failure"
                | "sink_stop_failure" | "no_pcm_output")
        {
            return Err("completion_unavailable");
        }
        Ok(json!({"schema_version":1,"generation":view.generation,"reason":view.reason,
            "terminal_observed":view.terminal_observed,"decoder_integrity_verified":false,
            "sink_stop_ack":view.sink_stop_ack,"helper_stop_ack":view.helper_stop_ack,
            "failed":view.failed,"pcm_samples":view.pcm_samples,"pcm_nonzero":view.pcm_nonzero}))
    });
    match result {
        Ok(value) => json!({"v":7,"ok":true,"accepted":false,"error":null,"completion":value}),
        Err(error) => json!({"v":7,"ok":false,"accepted":false,"error":error,"completion":null}),
    }
}

// Typed Request remains deny_unknown_fields/non_null. The bounded raw JSON is
// consulted only after that parse fails, to keep recognizably intended COMPLETION
// refusals free of catalog/account state. Every other legacy refusal is unchanged.
fn completion_parse_error(bytes: &[u8]) -> Option<Value> {
    let value = serde_json::from_slice::<Value>(bytes).ok()?;
    (value.get("command").and_then(Value::as_str) == Some("completion"))
        .then(|| completion_reply(Err("invalid_request")))
}

fn catalog_geometry_parse_error(bytes: &[u8]) -> Option<Value> {
    let value=serde_json::from_slice::<Value>(bytes).ok()?;
    (value.get("command").and_then(Value::as_str)==Some("catalog_geometry")).then(||
        json!({"v":7,"ok":false,"accepted":false,"error":"invalid_request","catalog_geometry":null}))
}

fn catalog_geometry_reply(request: &Request, state: &State) -> Value {
    let result = (|| {
        request.validate()?;
        if request.instance_id.as_deref()!=Some(state.instance.as_str())
            || request.generation!=Some(state.generation) || request.offset!=Some(state.offset) {
            return Err("stale_catalog");
        }
        if state.mutations_closed || !state.grant_present || state.busy || state.load_queued
            || state.phase!="ready" || state.error.is_some() || !state.paging_qualified {
            return Err("catalog_geometry_unavailable");
        }
        let geometry=state.catalog_geometry.ok_or("catalog_geometry_unavailable")?;
        Ok(json!({"schema_version":1,"generation":state.generation,"offset":state.offset,
            "eligible_inline_tracks":geometry.eligible_inline_tracks,"root_page_count":geometry.root_page_count,
            "last_page_next_link":geometry.last_page_next_link,"unresolved_page_hydration":geometry.unresolved_page_hydration}))
    })();
    match result {
        Ok(value)=>json!({"v":7,"ok":true,"accepted":false,"error":null,"catalog_geometry":value}),
        Err(error)=>json!({"v":7,"ok":false,"accepted":false,"error":error,"catalog_geometry":null}),
    }
}

fn track_durations_parse_error(bytes: &[u8]) -> Option<Value> {
    let value=serde_json::from_slice::<Value>(bytes).ok()?;
    (value.get("command").and_then(Value::as_str)==Some("track_durations")).then(||
        json!({"v":7,"ok":false,"accepted":false,"error":"invalid_request","track_durations":null}))
}

// Numeric-only catalog observation. Existing STATUS rows stay three-field.
fn track_durations_reply(request: &Request, state: &State) -> Value {
    let result = (|| {
        request.validate()?;
        if request.instance_id.as_deref() != Some(state.instance.as_str())
            || request.generation != Some(state.generation) || request.offset != Some(state.offset) {
            return Err("stale_catalog");
        }
        if !state.grant_present || state.busy || state.phase != "ready" || state.error.is_some()
            || !match state.library.as_ref() {
                Some(view) => (matches!(view.view, "playlist" | "album" | "tracks" | "track")
                    || (view.view=="filter" && view.filter_root==Some(catalog::library_browser::FilterRoot::Liked)))
                    && view.entries.is_empty() && !view.scanning,
                None => state.paging_qualified,
            } || state.tracks.is_empty() || state.tracks.len() > catalog::ROWS {
            return Err("track_durations_unavailable");
        }
        let rows: Vec<Value> = state.tracks.iter().enumerate().map(|(index, row)|
            json!({"index":index,"duration_ms":row.duration_ms})).collect();
        Ok(json!({"schema_version":1,"generation":state.generation,"offset":state.offset,"rows":rows}))
    })();
    match result {
        Ok(value) => json!({"v":7,"ok":true,"accepted":false,"error":null,"track_durations":value}),
        Err(error) => json!({"v":7,"ok":false,"accepted":false,"error":error,"track_durations":null}),
    }
}

fn dispatch(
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
        if request.command == Command::Status {
            return Ok(false);
        }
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
        if (state.generation_exhausted
            || state.generation == u64::MAX
            || job_limit_reached(state.jobs, crate::service_config::persistent()))
            && request.command != Command::Status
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
                if let Some(context) = &state.recovery_context { context.request_logout();context.fixture_logout_cutover(); }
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
        if request.command == Command::Logout
            && !state.grant_present
            && counts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .logout_completed
        {
            return Ok(false);
        }
        if state.generation_exhausted
            || state.generation == u64::MAX
            || job_limit_reached(state.jobs, crate::service_config::persistent())
        {
            return Err("operation_limit");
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
            if !state.grant_present && request.command != Command::Logout {
                return Err("setup_required");
            }
            if !state.enrollment_allowed && !state.grant_present {
                return Err("recovery_required");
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
                    // The new intent: neither the old queue's boundary nor its last active track may be restored.
                    state.queue.select_admitted();state.last_active=None;
                    Job::Select(uri, index)
                }
                Command::Pause | Command::Resume | Command::Stop => {
                    if request.instance_id.as_deref() != Some(state.instance.as_str()) {
                        return Err("stale_instance");
                    }
                    if !state.playback_enabled {
                        return Err("playback_unqualified");
                    }
                    if request.generation != Some(state.playback.generation) {
                        return Err("stale_playback");
                    }
                    if state.playback.failed {
                        return Err("playback_failed");
                    }
                    if state.playback.control_pending {
                        return Err("busy");
                    }
                    match request.command {
                        Command::Pause if state.playback.phase == "playing" => Job::Pause,
                        Command::Resume if state.playback.phase == "paused" => Job::Resume,
                        Command::Stop
                            if matches!(state.playback.phase, "playing" | "paused" | "ended") =>
                        {
                            Job::Stop
                        }
                        _ => return Err("playback_state"),
                    }
                }
                Command::Logout => Job::Logout,
                _ => return Err("invalid_parameters"),
            };
            jobs.try_send(job).map_err(|_| "busy")?;
            state.queue.user_action();
            if request.command == Command::Logout {
                if let Some(context) = &state.recovery_context { context.request_logout();context.fixture_logout_cutover(); }
            }
            state.busy = true;
            state.error = None;
            match request.command {
                Command::Search => {
                    state.clear();
                    if state.paging_enabled {state.paging_root=catalog_root.clone();}
                    state.phase = "searching";
                    state.work = WorkKind::Catalog;
                }
                Command::SavedTracks => {
                    state.clear();
                    if state.paging_enabled {state.paging_root=catalog_root.clone();}
                    state.phase = "library_loading";
                    state.work = WorkKind::Catalog;
                }
                Command::LibraryProbe => { state.work = WorkKind::Catalog; }
                Command::LibraryPlaylists | Command::LibraryAlbums | Command::SearchCategories | Command::LibraryFilter | Command::LibraryRecent | Command::LibraryOpen
                | Command::LibraryNext | Command::LibraryPrevious | Command::LibraryBack => {
                    // Preserve the last window while busy/error, but invalidate old commands immediately.
                    state.generation+=1; // Checked before queue admission above.
                    let generation=state.generation;state.artwork.navigate(generation);
                    state.paging_qualified=false;state.native_next_link_body_validated=false;
                    state.paging_root=None;state.catalog_geometry=None;
                    state.phase="library_loading";state.work=WorkKind::Catalog;
                }
                Command::Select => {
                    // Catalog rows/generation remain intact. Only the separate native
                    // playback view may claim loading or playing.
                    let pair=state.tracks[request.index.unwrap() as usize].art;let before=state.playback.generation;
                    state.artwork.selected(pair,before);
                    state.load_queued = true;
                    state.work = WorkKind::Select;
                }
                Command::Pause | Command::Resume | Command::Stop => {}
                _ => {
                    state.clear();
                    state.phase = "signing_out";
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
enum Incoming { Request(Request), Art(catalog::artwork::Request), Invalid(Value) }
// Polls deserialize straight into Request, avoiding untagged Content buffering.
// Malformed requests retain the existing fallback and refusal envelopes.
fn parse_incoming(bytes:&[u8])->serde_json::Result<Incoming> {
    if let Ok(request)=serde_json::from_slice::<Request>(bytes) {return Ok(Incoming::Request(request));}
    serde_json::from_slice(bytes)
}
async fn request_line(stream:&mut UnixStream)->std::io::Result<Zeroizing<Vec<u8>>> {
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
async fn handle(
    mut stream: UnixStream,
    state: Shared,
    jobs: mpsc::Sender<Job>,
    playback_controls: mpsc::Sender<Control>,
    cancel: watch::Sender<Option<u64>>,
    counts: Counters,
) {
    if !peer(&stream) {
        return;
    }
    let exchange = async {
        let Ok(bytes)=request_line(&mut stream).await else {return;};
        let (mut response, version) = match parse_incoming(&bytes) {
            Ok(Incoming::Request(request)) => {
                let version=request.v;
                if request.command==Command::Status {
                    if let Ok(encoded)=serde_json::to_vec(&status_reply(request,&state,&counts)) {
                        let mut encoded=Zeroizing::new(encoded);
                        if encoded.len()<=catalog::RESPONSE_MAX {encoded.push(b'\n');let _=stream.write_all(&encoded).await;}
                    }
                    return;
                }
                let response=dispatch(request, &state, &jobs, &playback_controls, &cancel, &counts);
                (response,version as u64)
            },
            Ok(Incoming::Art(request)) => { let version=request.v; (artwork_reply(request.validate().map(|_|request),&state),version as u64) },
            parsed => {
                let value=match parsed {Ok(Incoming::Invalid(value))=>value,_=>Value::Null};
                let version=value.get("v").and_then(Value::as_u64).unwrap_or(7);
                let response=match value.get("command").and_then(Value::as_str) {
                    Some("art_get"|"art_cancel")=>catalog::artwork::envelope(Err("invalid_request")),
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
    let _ = tokio::time::timeout(Duration::from_millis(750), exchange).await;
}

#[derive(Clone, Copy, PartialEq)]
enum Scenario {
    Success,
    Denied,
    Expired,
    SlowDown,
    Cancel,
    SaveUnconfirmed,
    AuthFailed,
}
fn scenario(fixture: bool) -> Result<Scenario> {
    let raw = std::env::var_os("DISC_ENROLLMENT_FIXTURE_SCENARIO");
    if !fixture && raw.is_some() {
        return Err(Failure::new("arguments", 7));
    }
    let supplied = raw
        .map(|value| {
            value
                .into_string()
                .map_err(|_| Failure::new("arguments", 3))
        })
        .transpose()?;
    match supplied.as_deref().unwrap_or("success") {
        "success" => Ok(Scenario::Success),
        "denied" => Ok(Scenario::Denied),
        "expired" => Ok(Scenario::Expired),
        "slow_down" => Ok(Scenario::SlowDown),
        "cancel" => Ok(Scenario::Cancel),
        "save_unconfirmed" => Ok(Scenario::SaveUnconfirmed),
        "auth_failed" => Ok(Scenario::AuthFailed),
        _ => Err(Failure::new("arguments", 3)),
    }
}
fn store_entries(directory: &std::fs::File) -> std::result::Result<(), VaultError> {
    let entries = fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd()))
        .map_err(|_| VaultError::Directory)?;
    let mut count = 0;
    for entry in entries {
        count += 1;
        if count > 2 {
            return Err(VaultError::Format);
        }
        let entry = entry.map_err(|_| VaultError::Directory)?;
        let name = entry.file_name();
        if name != "key.bin" && name != "credentials.vault" {
            return Err(VaultError::Format);
        }
        let info = fs::symlink_metadata(entry.path()).map_err(|_| VaultError::File)?;
        if !info.is_file()
            || info.uid() != unsafe { libc::geteuid() }
            || info.mode() & 0o7777 != 0o600
            || info.nlink() != 1
        {
            return Err(VaultError::Permissions);
        }
        if (name == "key.bin" && info.len() != 32)
            || (name == "credentials.vault" && !(40..=24616).contains(&info.len()))
        {
            return Err(VaultError::Limit);
        }
    }
    Ok(())
}
fn open_store() -> std::result::Result<(Vault, Option<Payload>), VaultError> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(crate::service_config::vault_dir())
        .map_err(|_| VaultError::Directory)?;
    let info = directory.metadata().map_err(|_| VaultError::Directory)?;
    if !info.is_dir() || info.uid() != unsafe { libc::geteuid() } || info.mode() & 0o7777 != 0o700 {
        return Err(VaultError::Permissions);
    }
    let vault = Vault::open(crate::service_config::vault_dir())?;
    let current = fs::symlink_metadata(crate::service_config::vault_dir())
        .map_err(|_| VaultError::Directory)?;
    if (info.dev(), info.ino()) != (current.dev(), current.ino()) {
        return Err(VaultError::Directory);
    }
    store_entries(&directory)?;
    let payload = vault.load(CLIENT, None, None)?;
    Ok((vault, payload))
}
fn validated_empty(vault: Vault) -> std::result::Result<Vault, VaultError> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(crate::service_config::vault_dir())
        .map_err(|_| VaultError::Directory)?;
    let info = directory.metadata().map_err(|_| VaultError::Directory)?;
    if !info.is_dir() || info.uid() != unsafe { libc::geteuid() } || info.mode() & 0o7777 != 0o700 {
        return Err(VaultError::Permissions);
    }
    store_entries(&directory)?;
    if vault.load(CLIENT, None, None)?.is_some() {
        return Err(VaultError::Identity);
    }
    Ok(vault)
}
struct FsOutcome<T> {
    value: std::result::Result<T, VaultError>,
    uncertain: bool,
}
async fn owned_fs<T: Send + 'static>(
    operation: impl FnOnce() -> std::result::Result<T, VaultError> + Send + 'static,
) -> Result<FsOutcome<T>> {
    owned_fs_until(operation, Duration::from_secs(10)).await
}
async fn owned_fs_until<T: Send + 'static>(
    operation: impl FnOnce() -> std::result::Result<T, VaultError> + Send + 'static,
    limit: Duration,
) -> Result<FsOutcome<T>> {
    let mut task = tokio::task::spawn_blocking(operation);
    let (joined, uncertain) = tokio::select! {
        result=&mut task=>(result,false),
        _=tokio::time::sleep(limit)=>(task.await,true),
    };
    // Never detach a filesystem task or release its captured Vault while its result is unknown.
    Ok(FsOutcome {
        value: joined.map_err(|_| Failure::new("enrollment_vault", 13))?,
        uncertain,
    })
}
fn cancellation(
    mut stop: watch::Receiver<bool>,
    mut cancel: watch::Receiver<Option<u64>>,
    id: u64,
    deadline: Option<Instant>,
) -> Cancellation {
    Box::pin(async move {
        loop {
            if *stop.borrow()
                || (id != 0 && *cancel.borrow() == Some(id))
                || deadline.is_some_and(|d| Instant::now() >= d)
            {
                return Ok(());
            }
            tokio::select! {
                result=stop.changed()=>if result.is_err(){return Ok(());},
                result=cancel.changed()=>if result.is_err(){return Ok(());},
                _=async{if let Some(d)=deadline{tokio::time::sleep_until(d).await}else{std::future::pending::<()>().await}}=>return Ok(()),
            }
        }
    })
}
fn fixture_payload() -> Payload {
    Payload {
        client_id: CLIENT.into(),
        device_id: "01234567-89ab-4cde-8fab-0123456789ab".into(),
        native_username: "SYNTHETIC-VAULT-USER".into(),
        credentials: Credentials {
            username: Some("SYNTHETIC-VAULT-USER".into()),
            auth_type: AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
            auth_data: b"SYNTHETIC-VAULT-CREDENTIALS".to_vec(),
        },
    }
}
fn fixture_valid(payload: &Payload) -> bool {
    let expected = fixture_payload();
    payload.valid()
        && payload.client_id == expected.client_id
        && payload.device_id == expected.device_id
        && payload.native_username == expected.native_username
        && payload.credentials.auth_data == expected.credentials.auth_data
}
struct Authenticated {
    session: Option<OwnedSession>,
    payload: Payload,
}
impl Authenticated {
    fn validate(&self) -> bool {
        self.payload.valid()
            && account::valid_native_username(&self.payload.native_username)
            && self.payload.credentials.username.as_deref()
                == Some(self.payload.native_username.as_str())
            && self.session.as_ref().is_none_or(|s| {
                s.0.client_id() == self.payload.client_id
                    && s.0.device_id() == self.payload.device_id
                    && s.0.username() == self.payload.native_username
            })
    }
}
struct Owner {
    auth: Authenticated,
    vault: Vault,
}
fn config(device: Option<&str>) -> Result<SessionConfig> {
    let mut config = SessionConfig::default();
    if config.client_id != CLIENT {
        return Err(Failure::new("host_guard", 9));
    }
    if let Some(device) = device {
        config.device_id = device.into();
    }
    config.autoplay = Some(false);
    config.tmp_dir = crate::service_config::scratch_dir().into();
    config.tls_connector =
        Some(disc_trust::production_connector().map_err(|_| Failure::new("production_trust", 13))?);
    Ok(config)
}
async fn authenticate(
    mut credentials: crate::persistence::OwnedCredentials,
    config: SessionConfig,
    phase: &'static str,
    cancel: &mut Cancellation,
) -> Result<Authenticated> {
    let session = memory_session(config.clone())?;
    let credentials = crate::bounded(
        "enrollment_auth",
        75,
        async {
            authenticate_named(
                &session.0,
                credentials.take(),
                &mut Flags::default(),
                false,
                phase,
            )
            .await
        },
        cancel,
    )
    .await?;
    let auth = Authenticated {
        payload: Payload {
            client_id: config.client_id,
            device_id: config.device_id,
            native_username: session.0.username(),
            credentials,
        },
        session: Some(session),
    };
    if !auth.validate() {
        return Err(Failure::new("enrollment_auth", 7));
    }
    Ok(auth)
}
fn phase(state: &Shared, id: u64, name: &'static str, busy: bool) -> Result<()> {
    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
    if state.authorization.id != id {
        return Err(Failure::new("enrollment", 9));
    }
    state.auth_phase(name, busy);
    state.authorization.cancelable = name == "authenticating";
    Ok(())
}

async fn attempt(
    fixture: bool,
    scenario: Scenario,
    id: u64,
    state: &Shared,
    counts: &Counters,
    stopping: &watch::Receiver<bool>,
    control: &watch::Receiver<Option<u64>>,
) -> Result<Authenticated> {
    let mut cancel = cancellation(stopping.clone(), control.clone(), id, None);
    let start = Instant::now();
    let production = if fixture {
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
            &mut cancel,
        )
        .await?;
        None
    } else {
        let tls =
            disc_trust::production_connector().map_err(|_| Failure::new("production_trust", 13))?;
        let client = HttpClient::with_tls(None, tls);
        let grant = crate::bounded(
            "device_authorize",
            10,
            async {
                {
                    let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
                    counts.authorize_requests = counts.authorize_requests.saturating_add(1);
                }
                flow::authorize_memory(&client, CLIENT).await
            },
            &mut cancel,
        )
        .await?;
        Some((client, grant))
    };
    let deadline = production.as_ref().map_or(
        start + Duration::from_secs(if scenario == Scenario::Expired { 3 } else { 8 }),
        |(_, g)| g.deadline,
    );
    {
        let mut status = state.lock().unwrap_or_else(|e| e.into_inner());
        if status.authorization.id != id || *control.borrow() == Some(id) || *stopping.borrow() {
            return Err(Failure::new("enrollment", 1));
        }
        status.auth_phase("awaiting_user", true);
        status.authorization.cancelable = true;
        let (uri, code) = production.as_ref().map_or(
            (
                "https://spotify.com/pair",
                "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW",
            ),
            |(_, g)| (g.verification_uri(), g.user_code()),
        );
        status.authorization.phone_url = uri.into();
        status.private = Some(PrivatePair {
            uri: uri.into(),
            code: Zeroizing::new(code.into()),
            deadline,
        });
    }
    let mut stats = flow::Stats::default();
    let mut tokens = None;
    let polled = if let Some((client, grant)) = &production {
        crate::bounded(
            "device_poll",
            240,
            flow::poll_memory(client, CLIENT, grant, &mut stats),
            &mut cancel,
        )
        .await
        .map(|value| tokens = Some(value))
    } else {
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
            &mut cancel,
        )
        .await
    };
    {
        let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
        counts.poll_requests = counts.poll_requests.saturating_add(stats.poll_requests);
        counts.slow_downs = counts.slow_downs.saturating_add(stats.slow_downs);
    }
    polled?;
    if Instant::now() >= deadline {
        return Err(Failure::new("device_poll", 4));
    }
    if *control.borrow() == Some(id) || *stopping.borrow() {
        return Err(Failure::new("enrollment", 1));
    }
    drop(production);
    phase(state, id, "authenticating", true)?;
    // The native code/device secret is gone before Session authentication starts.
    let result = if fixture {
        crate::bounded(
            "enrollment_auth",
            1,
            async {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if scenario == Scenario::AuthFailed {
                    return Err(Failure::new("enrollment_auth", 7));
                }
                Ok(Authenticated {
                    session: None,
                    payload: fixture_payload(),
                })
            },
            &mut cancel,
        )
        .await
    } else {
        let token = tokens
            .take()
            .ok_or_else(|| Failure::new("device_poll", 3))?;
        let credentials = crate::persistence::OwnedCredentials::new(
            Credentials::with_access_token(token.access_token.as_str()),
        );
        drop(token);
        authenticate(
            credentials,
            config(None)?,
            "enrollment_initial",
            &mut cancel,
        )
        .await
    };
    let auth = result?;
    if !auth.validate() {
        return Err(Failure::new("enrollment_auth", 7));
    }
    if *control.borrow() == Some(id) || *stopping.borrow() {
        return Err(Failure::new("enrollment", 1));
    }
    Ok(auth)
}

// A closed watch is permanently ready. Retire it and let the existing fallback
// timer service state changes that do not have a Player event.
async fn playback_change(changed: &mut Option<watch::Receiver<()>>) {
    if let Some(receiver) = changed {
        if receiver.changed().await.is_ok() { return; }
    }
    *changed = None;
    std::future::pending::<()>().await;
}

// Own the operation future while servicing the separate control lane. Only selection
// is discarded by Stop; catalog browsing survives Pause/Resume/Stop. Logout discards
// either operation before the actor closes its Player and releases authenticated state.
async fn during<T, F: std::future::Future<Output = Result<T>>>(
    future: F,
    selecting: bool,
    player: Option<&ResidentPlayer>,
    state: &Shared,
    counts: &Counters,
    controls: &mut mpsc::Receiver<Control>,
    stopping: &watch::Receiver<bool>,
    authorization_cancel: &watch::Receiver<Option<u64>>,
    budget: Option<Instant>,
) -> Result<Operation<T>> {
    let mut future = Some(Box::pin(future));
    let mut playback_changed = player.map(|p|p.handle().subscribe());
    loop {
        tokio::select! { biased;
            control = controls.recv() => {
                let Some(control) = control else { return Err(Failure::new("resident_playback",13)); };
                let current=match player {Some(p)=>p.handle().snapshot().unwrap_or_else(|_|state.lock().unwrap_or_else(|e|e.into_inner()).playback),None=>state.lock().unwrap_or_else(|e|e.into_inner()).playback};
                if current.generation!=control.generation { state.lock().unwrap_or_else(|e|e.into_inner()).control_queued=false;continue; }
                if matches!(control.kind, ControlKind::Logout) {
                    drop(future.take());
                    let context=state.lock().unwrap_or_else(|e|e.into_inner()).recovery_context.clone();
                    if context.as_ref().is_some_and(|c|c.observe_invalid(state)) {
                        return Err(Failure::new("session_invalidated",1));
                    }
                    let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
                    status.control_queued=false; status.work=WorkKind::Logout;status.queue.disarm();
                    status.clear(); status.phase="signing_out"; status.busy=true;
                    return Ok(Operation::Logout);
                }
                if selecting && matches!(control.kind,ControlKind::Stop) { drop(future.take()); }
                apply_control(control,player,state,counts,stopping,authorization_cancel,budget).await?;
                if selecting && state.lock().unwrap_or_else(|e|e.into_inner()).playback.failed {
                    drop(future.take());
                }
                if selecting && future.is_none() { return Ok(Operation::Stopped); }
            }
            result = future.as_mut().unwrap().as_mut() => return result.map(Operation::Complete),
            ticket=async {
                if let Some(ticket)=queue_actor::natural(state,true) {return Some(ticket);}
                // Recovery/work/control state can change without a Player event.
                tokio::select! {
                    _=playback_change(&mut playback_changed)=>{},
                    _=tokio::time::sleep(Duration::from_secs(1))=>{},
                }
                queue_actor::natural(state,true)
            },if !selecting=>{
                if let Some(ticket)=ticket {
                    let mut cancel=cancellation(stopping.clone(),authorization_cancel.clone(),0,budget);
                    let result=Box::pin(during(queue_actor::run(ticket,player,state,&mut cancel),true,player,
                        state,counts,controls,stopping,authorization_cancel,budget)).await;
                    queue_actor::finish(state,&result);
                    if matches!(result,Ok(Operation::Logout)){drop(future.take());return Ok(Operation::Logout);}
                }
            },
        }
    }
}
async fn apply_control(
    command: Control,
    player: Option<&ResidentPlayer>,
    state: &Shared,
    counts: &Counters,
    stopping: &watch::Receiver<bool>,
    authorization_cancel: &watch::Receiver<Option<u64>>,
    budget: Option<Instant>,
) -> Result<()> {
    let view = match player {
        Some(p) => p.handle().snapshot().unwrap_or_else(|_|state.lock().unwrap_or_else(|e|e.into_inner()).playback),
        None => state.lock().unwrap_or_else(|e|e.into_inner()).playback,
    };
    if view.generation != command.generation {
        state.lock().unwrap_or_else(|e|e.into_inner()).control_queued=false;
        return Ok(()); // Already fenced; never replay an old control into a new Player.
    }
    if matches!(command.kind,ControlKind::Stop) {state.lock().unwrap_or_else(|e|e.into_inner()).queue.disarm();}
    let mut cancellation = cancellation(stopping.clone(), authorization_cancel.clone(), 0, budget);
    let result = match command.kind {
        ControlKind::Stop if (matches!(view.phase, "idle" | "stopped") && !view.load_pending)
            || (player.is_none() && state.lock().unwrap_or_else(|e|e.into_inner()).work==WorkKind::Select) => {
            Ok(())
        }
        ControlKind::Pause => match player {
            Some(p) => p.pause(&mut cancellation).await,
            None => Err(Failure::new("resident_playback", 9)),
        },
        ControlKind::Resume => match player {
            Some(p) => p.resume(&mut cancellation).await,
            None => Err(Failure::new("resident_playback", 9)),
        },
        ControlKind::Stop => match player {
            Some(p) => p.stop(&mut cancellation).await,
            None => Err(Failure::new("resident_playback", 9)),
        },
        ControlKind::Logout => Err(Failure::new("resident_playback", 9)),
    };
    let mut status = state.lock().unwrap_or_else(|e| e.into_inner());
    status.control_queued = false;
    status.playback = match player {
        Some(p) => p.handle().snapshot().unwrap_or_else(|_|{let mut failed=view;failed.failed=true;failed}),
        None => view,
    };
    if !player.is_some_and(ResidentPlayer::is_session_invalid) {
        if let Err(error)=&result {playback_failure_diagnostic(error);status.playback_failed_with(error);}
        record_playback(counts, &status.playback);
        return Ok(());
    }
    result
}
async fn worker(
    fixture: bool,
    scenario: Scenario,
    state: Shared,
    counts: Counters,
    jobs: mpsc::Receiver<Job>,
    playback_controls: mpsc::Receiver<Control>,
    stopping: watch::Receiver<bool>,
    control: watch::Receiver<Option<u64>>,
) -> Result<()> {
    worker_epoch(fixture, scenario, state, counts, jobs, playback_controls, stopping, control, None, false).await
}
async fn worker_epoch(
    fixture: bool,
    scenario: Scenario,
    state: Shared,
    counts: Counters,
    mut jobs: mpsc::Receiver<Job>,
    mut playback_controls: mpsc::Receiver<Control>,
    stopping: watch::Receiver<bool>,
    control: watch::Receiver<Option<u64>>,
    context: Option<Arc<epoch_recovery::Context>>,
    skip_open: bool,
) -> Result<()> {
    let mut skip=skip_open;
    loop {
        let again=worker_cycle(fixture,scenario,state.clone(),counts.clone(),&mut jobs,&mut playback_controls,stopping.clone(),control.clone(),context.clone(),skip).await?;
        if !again {return Ok(());}
        skip=true;
    }
}
fn invariant_diagnostic(phase:&'static str) {
    librespot_core::disc_eprintln!("{}",json!({"event":"disc_invariant_v1","phase":phase}));
}

// Result fences are local admission failures, never session/custody failures.
// A stale result must not overwrite a newer operation's state.
fn contain_publication_invariant(status:&mut State,job:&Job,library_ready:bool,window_ready:bool)->bool {
    let (phase,current)=match job {
        Job::Library(library) if library_result_current(status,library).is_err() || !library_ready =>
            ("library_result",status.instance==library.instance && status.generation==library.generation),
        Job::Page(page) if status.mutations_closed || status.instance!=page.instance || status.generation!=page.generation
            || status.paging_root.as_ref()!=Some(&page.root) || !window_ready =>
            ("catalog_result",status.instance==page.instance && status.generation==page.generation),
        _=>return false,
    };
    invariant_diagnostic(phase);
    if current && !status.mutations_closed {
        status.busy=false;status.load_queued=false;status.work=WorkKind::None;
        status.phase="error";
        status.error=Some(if matches!(job,Job::Library(_)) {"library_unavailable"}else{"operation_failed"});
    }
    true
}

async fn worker_cycle(
    fixture: bool,
    scenario: Scenario,
    state: Shared,
    counts: Counters,
    mut jobs: &mut mpsc::Receiver<Job>,
    mut playback_controls: &mut mpsc::Receiver<Control>,
    stopping: watch::Receiver<bool>,
    control: watch::Receiver<Option<u64>>,
    context: Option<Arc<epoch_recovery::Context>>,
    skip_open: bool,
) -> Result<bool> {
    if !context.as_ref().is_some_and(|c|c.resume_pending()) {state.lock().unwrap_or_else(|e|e.into_inner()).queue.reset();}
    let mut owner: Option<Owner> = None;
    let mut store: Option<Vault> = None;
    let mut budget: Option<Instant> = None;
    let mut scratch_prepared = false;
    let mut player: Option<ResidentPlayer> = None;
    let mut fixture_session: Option<OwnedSession> = None;
    let mut pager: Option<catalog::paging::Pager> = None;
    let mut library_browser: Option<catalog::library_browser::Browser> = None;
    let mut filter_cache = catalog::library_browser::FilterCache::default();
    let mut generated_catalog = catalog::paging::Generated::default();
    let mut retry_payload: Option<Payload> = None;
    let mut logout_erased = false;
    // Auth/vault owners remain outside this block so every early return reconciles
    // the retained Player before credentials or filesystem ownership are released.
    let result: Result<()> = async {
    if !skip_open {
    let held=context.as_ref().and_then(|c|c.take_held());
    let continuing=held.is_some();
    let opened = if let Some(held)=held {
        FsOutcome { value:Ok((held.vault,Some(held.payload))),uncertain:false }
    } else { owned_fs(open_store).await? };
    match opened.value {
        Ok((vault, payload)) if !opened.uncertain => {
            store = Some(vault);
            if *stopping.borrow() || context.as_ref().is_some_and(|c|c.logout()) {
                retry_payload=payload;
                return Ok(());
            }
            if let Some(mut original) = payload {
                if context.is_some() {epoch_recovery::recovering(&mut state.lock().unwrap_or_else(|e|e.into_inner()));}
                counts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .vault_loaded = true;
                let mut cancel = cancellation(stopping.clone(), control.clone(), 0, None);
                if continuing {
                    let context=context.as_ref().ok_or_else(||Failure::new("session_recovery",13))?;
                    if context.backoff().await.is_err() { retry_payload=Some(original); return Ok(()); }
                }
                if let Some(c)=context.as_ref().filter(|c|c.resume_exhausted()) {
                    c.fail_resume(&mut state.lock().unwrap_or_else(|e|e.into_inner()));
                }
                let auth = if let Some(context)=&context {
                    context.authenticate(&original,&mut cancel).await
                } else if fixture {
                    if !fixture_valid(&original) {
                        Err(Failure::new("cold_resume", 7))
                    } else {
                        crate::bounded(
                            "cold_resume",
                            1,
                            async {
                                tokio::time::sleep(Duration::from_millis(250)).await;
                                Ok(Authenticated {
                                    session: None,
                                    payload: fixture_payload(),
                                })
                            },
                            &mut cancel,
                        )
                        .await
                    }
                } else {
                    let config = config(Some(&original.device_id))?;
                    authenticate(
                        crate::persistence::OwnedCredentials::new(std::mem::take(
                            &mut original.credentials,
                        )),
                        config,
                        "cold_resume",
                        &mut cancel,
                    )
                    .await
                };
                if *stopping.borrow() {
                    retry_payload=Some(original);
                    return Ok(());
                }
                if context.as_ref().is_some_and(|c|c.logout()) { retry_payload=Some(original); return Ok(()); }
                if let Err(error)=&auth {
                    if let Some(c)=context.as_ref().filter(|c|c.resume_pending()&&(c.resume_exhausted()||!epoch_recovery::retryable(error))) {
                        c.fail_resume(&mut state.lock().unwrap_or_else(|e|e.into_inner()));
                    }
                }
                match auth {
                    Err(error) if context.is_some() && epoch_recovery::retryable(&error) => {
                        context.as_ref().unwrap().failed_attempt(&error);
                        context.as_ref().unwrap().mark_retry();
                        context.as_ref().unwrap().retry_after(error.retry_after);
                        epoch_recovery::recovering(&mut state.lock().unwrap_or_else(|e|e.into_inner()));
                        retry_payload=Some(original); return Ok(());
                    }
                    Err(error) if context.is_some() => {
                        let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
                        status.clear();status.auth_phase("error",false);status.phase="signed_out";
                        status.grant_present=false;status.enrollment_allowed=true;status.refused_grant=true;
                        status.error=Some(error.auth_reason.unwrap_or("authentication_failed"));
                    },
                    Ok(auth)
                        if auth.payload.native_username == original.native_username
                            && auth.payload.device_id == original.device_id
                            && auth.payload.client_id == original.client_id =>
                    {
                        if let Some(c)=&context {c.mark_authenticated();}
                        budget = authenticated_budget(fixture);
                        counts
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .authenticated = !fixture;
                        state.lock().unwrap_or_else(|e| e.into_inner()).phase = if context.is_some(){"recovering"}else{"saving"};
                        let vault = store.take().unwrap();
                        let uncertain_fixture=context.as_ref().is_some_and(|c|c.fixture.as_ref().is_some_and(|f|f.lock().unwrap_or_else(|e|e.into_inner()).uncertain_commit));
                        let accept_fixture=context.as_ref().is_some_and(|c|c.fixture.as_ref().is_some_and(|f|f.lock().unwrap_or_else(|e|e.into_inner()).accept_error));
                        let context_io=context.clone();
                        let limit=if uncertain_fixture {Duration::from_millis(1)}else{Duration::from_secs(10)};
                        let committed = owned_fs_until(move || {
                            if let Some(context)=&context_io {context.fixture_fs(true);}
                            if uncertain_fixture || accept_fixture {std::thread::sleep(Duration::from_millis(25));}
                            if fixture {
                                std::thread::sleep(Duration::from_millis(250));
                            }
                            let commit = vault.save(&auth.payload);
                            if let Some(context)=&context_io {context.fixture_fs(false);}
                            let commit=commit?;
                            Ok((vault, auth, commit))
                        },limit)
                        .await?;
                        if let Ok((vault, auth, commit)) = committed.value {
                            if commit == Commit::Durable && !committed.uncertain {
                                filter_cache.clear();
                                owner = Some(Owner { auth, vault });
                                let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
                                counts.vault_loaded = true;
                                counts.vault_commit_durable = true;
                                counts.authenticated = !fixture;
                                counts.restores_completed = counts.restores_completed.saturating_add(1);
                            } else {
                                store = Some(vault);
                                drop(auth);
                                if context.is_some(){return Err(Failure::new("enrollment_vault",13));}
                                recovery(&state, &counts, "save_unconfirmed");
                            }
                        } else {
                            if context.is_some(){return Err(Failure::new("enrollment_vault",13));}
                            recovery(&state, &counts, "save_unconfirmed");
                        }
                    }
                    _ => recovery(&state, &counts, "restore_failed"),
                }
            }
            if context.as_ref().is_some_and(|c|c.logout() || *c.global_stop.borrow()) {return Ok(());}
            let mut status = state.lock().unwrap_or_else(|e| e.into_inner());
            if owner.is_some() {
                status.artwork.reset();status.lyrics.reset();status.active_session=owner.as_ref().and_then(|o|o.auth.session.as_ref().map(|s|s.0.clone()));
                status.grant_present = true;
                status.auth_phase("complete", false);
                status.phase = "signed_in";
                status.enrollment_allowed = false;
            } else if status.error.is_none() {
                status.auth_phase("idle", false);
                status.phase = "signed_out";
                status.enrollment_allowed = true;
            }
        }
        _ => recovery(&state, &counts, "restore_failed"),
    }
    }
    if context.as_ref().is_some_and(|c|c.resume.lock().unwrap_or_else(|e|e.into_inner()).failed.is_none()
        && c.fixture.as_ref().is_some_and(|f|!f.lock().unwrap_or_else(|e|e.into_inner()).skip_player)) {
        if let Some(session)=owner.as_ref().and_then(|o|o.auth.session.as_ref()) {
            let fixture_state=context.as_ref().unwrap().fixture.as_ref().unwrap();
            let (helper,start)={let mut f=fixture_state.lock().unwrap_or_else(|e|e.into_inner());let start=f.start_pcm;f.start_pcm=false;(f.helper_path.clone(),start)};
            let retained=if let Some(path)=helper {ResidentPlayer::new_helper_fixture(session.0.clone(),path)?}else{ResidentPlayer::new(session.0.clone())};
            {let mut f=fixture_state.lock().unwrap_or_else(|e|e.into_inner());f.auto_players_constructed=f.auto_players_constructed.saturating_add(1);}
            if start {
                // Publish the observation handle before the helper can inspect DATA.
                let mut fixture = fixture_state.lock().unwrap_or_else(|e| e.into_inner());
                fixture.pcm_packet = Some(retained.fixture_start_pcm()?);
            }
            state.lock().unwrap_or_else(|e|e.into_inner()).playback_handle=Some(retained.handle());
            player=Some(retained);
        }
    }
    if let Some(c)=&context {
        if c.resume_pending() && owner.is_some() {
            {let mut s=state.lock().unwrap_or_else(|e|e.into_inner());s.busy=true;s.work=WorkKind::Recovery;}
            let restored:Result<()> = async {
                {let mut s=state.lock().unwrap_or_else(|e|e.into_inner());c.expire_resume(&mut s);}
                // Authentication has succeeded; only restore work spends this budget.
                if !c.resume_attempt() {return Err(Failure::new("session_recovery",1));}
                let mut observed=if let Some(observed)=c.fixture_restore(&state).await? {
                    if !c.restore_admitted(&mut state.lock().unwrap_or_else(|e|e.into_inner()),*stopping.borrow()) {return Err(Failure::new("session_recovery",1));}
                    observed
                } else {
                crate::managed_audio::ensure_available().await?;
                if !scratch_prepared {crate::service_config::prepare_scratch()?;scratch_prepared=true;}
                let (uri,view)={let saved=c.resume.lock().unwrap_or_else(|e|e.into_inner());
                    let saved=saved.saved.as_ref().ok_or_else(||Failure::new("session_recovery",1))?;
                    (queue_actor::resume_uri(&saved.queue).ok_or_else(||Failure::new("queue_stale",9))?.to_owned(),saved.view)};
                if player.is_none() {
                    let mut s=state.lock().unwrap_or_else(|e|e.into_inner());
                    if s.mutations_closed||!c.resume_pending()||c.logout()||*stopping.borrow(){return Err(Failure::new("session_recovery",1));}
                    let p=ResidentPlayer::new_after(s.active_session.clone().ok_or_else(||Failure::new("session_recovery",9))?,view.generation)?;
                    s.playback_handle=Some(p.handle());player=Some(p);
                }
                let p=player.as_ref().unwrap();
                let mut cancel=cancellation(stopping.clone(),control.clone(),0,budget);
                tokio::select! {biased;
                    _=async {while c.resume_pending()&&!c.logout(){tokio::time::sleep(Duration::from_millis(20)).await;}}=>return Err(Failure::new("session_recovery",1)),
                    result=async {
                        let (session,instance,generation)={let s=state.lock().unwrap_or_else(|e|e.into_inner());
                            (s.active_session.clone().ok_or_else(||Failure::new("session_recovery",9))?,s.instance.clone(),s.generation)};
                        // Host tests replace network preflight/encoded input only;
                        // admission, resident controls and confirmation waits stay real.
                        #[cfg(test)]
                        let fixture_load=c.fixture.as_ref().is_some_and(|f|f.lock().unwrap().real_restore);
                        #[cfg(not(test))]
                        let fixture_load=false;
                        let prepared=if fixture_load {None}else{Some(playback::preflight_resident(&session,&uri,false,&mut cancel).await?)};
                        c.fixture_restore_boundary(false).await;
                        {let mut s=state.lock().unwrap_or_else(|e|e.into_inner());
                            if !c.restore_admitted(&mut s,*stopping.borrow())||s.instance!=instance||s.generation!=generation||session.is_invalid(){return Err(Failure::new("session_recovery",1));}
                            let position=epoch_recovery::restore_position(view);
                            if let Some(prepared)=prepared {p.load_restore(&uri,prepared,position,true)?;}
                            #[cfg(test)]
                            if fixture_load {let _loaded=p.enqueue_strict_ogg_fixture_inner(crate::strict_ogg_fixtures::raw_encoded(),None,false,position,true)?;}
                        }
                        p.wait_restore(true,&mut cancel).await
                    }=>result?,
                }
                p.handle().snapshot()?
                };
                c.fixture_restore_boundary(true).await;
                // Load paused first. Reconcile the latest fenced intent before
                // publishing the queue; Pause can arrive during preflight/load
                // or while the replacement is transitioning to playing.
                loop {
                    let wait_for={
                        let mut s=state.lock().unwrap_or_else(|e|e.into_inner());
                        if !c.restore_admitted(&mut s,*stopping.borrow()){return Err(Failure::new("session_recovery",1));}
                        let mut resume=c.resume.lock().unwrap_or_else(|e|e.into_inner());
                        let saved=resume.saved.as_mut().ok_or_else(||Failure::new("session_recovery",1))?;
                        let paused=saved.ready_phase()=="paused";
                        if observed.phase!=saved.view.phase {
                            if let Some(p)=player.as_ref() {p.restore_control(paused)?;}
                            else if c.fixture.is_none() {return Err(Failure::new("session_recovery",9));}
                            if !paused {saved.play_sent=true;}
                            Some(paused)
                        } else {
                            queue_actor::restored(&mut saved.queue,observed.generation)?;
                            let saved=resume.saved.take().unwrap();
                            s.queue=saved.queue;s.playback=observed;
                            queue_actor::rearm_restored_art(&mut s,saved.view.generation);
                            s.last_active=Some((observed,s.queue.clone()));s.reconnecting=false;
                            s.busy=false;s.work=WorkKind::None;None
                        }
                    };
                    let Some(paused)=wait_for else {return Ok(());};
                    if c.fixture_control().await? {observed.phase=if paused {"paused"}else{"playing"};continue;}
                    let p=player.as_ref().unwrap();
                    let mut cancel=cancellation(stopping.clone(),control.clone(),0,budget);
                    tokio::select! {biased;
                        _=async {while c.resume_pending()&&!c.logout(){tokio::time::sleep(Duration::from_millis(20)).await;}}=>{
                            let _=p.cancel_restore();
                            return Err(Failure::new("session_recovery",1));
                        },
                        result=p.wait_restore(paused,&mut cancel)=>result?,
                    }
                    observed=p.handle().snapshot()?;
                }
            }.await;
            if let Err(error)=restored {
                playback_failure_diagnostic(&error);
                c.record_failure(&error);
                c.restore_failed();
                // A second AP loss has already requested local shutdown. Keep
                // the intent for that clean handoff; only global shutdown cancels.
                c.observe_invalid(&state);
                if c.resume_pending() && !*c.global_stop.borrow() && !c.logout() {
                    if c.invalidating() {c.refund_resume_attempt();return Ok(());}
                    if !c.resume_exhausted() && epoch_recovery::restore_retryable(&error) {
                        c.mark_retry();return Ok(());
                    }
                }
                // Cancellation still joins/stops the installed owner before returning to commands.
                let closed=if let Some(p)=player.as_mut(){p.close().await?;Some(p.handle().snapshot()?)}else{None};
                player=None;
                let mut s=state.lock().unwrap_or_else(|e|e.into_inner());s.playback_handle=None;
                if let Some(view)=closed {s.playback=view;}
                s.busy=false;s.work=WorkKind::None;s.reconnecting=false;
                if c.resume_pending()||c.resume.lock().unwrap_or_else(|e|e.into_inner()).failed.is_some(){c.fail_resume(&mut s);s.playback.failure.get_or_insert(error.playback_reason());}
                else {s.playback.phase="stopped";s.playback.sink_running=false;s.playback.control_pending=false;s.playback.load_pending=false;s.queue.reset();}
                drop(s);
                if c.logout() {return Ok(());}
            }
        } else if c.resume.lock().unwrap_or_else(|e|e.into_inner()).canceled {
            let mut s=state.lock().unwrap_or_else(|e|e.into_inner());
            if !s.playback.failed {s.playback.phase="stopped";s.playback.sink_running=false;s.playback.control_pending=false;s.playback.load_pending=false;}
            s.queue.reset();s.reconnecting=false;
        }
    }
    loop {
        if *stopping.borrow() {
            break;
        }
        // Explicit fixture-only admission gate: keep the IPC listener alive
        // while both a catalog job and priority Logout are queued. Production
        // has no gate and cannot set it through a request or service flag.
        let paging_gate=context.as_ref().and_then(|c|c.fixture.as_ref()).and_then(|f|{
            let mut f=f.lock().unwrap_or_else(|e|e.into_inner());
            let gate=f.paging_poll_gate.take();
            if gate.is_some(){f.paging_gate_waiting=true;}
            gate
        });
        if let Some(gate)=paging_gate {
            let mut stop=stopping.clone();
            tokio::select! {biased;
                _=stop.wait_for(|v|*v)=>break,
                result=gate=>{result.map_err(|_|Failure::new("catalog_paging_fixture",13))?;},
            }
        }
        let mut stop_wait = stopping.clone();
        let mut playback_changed=player.as_ref().map(|p|p.handle().subscribe());
        let job = tokio::select! {biased;
            _=stop_wait.wait_for(|v|*v)=>break,
            command=playback_controls.recv()=>{
                let Some(command)=command else { break; };
                if matches!(command.kind,ControlKind::Logout) {
                    if context.as_ref().is_some_and(|c|c.observe_invalid(&state)) { break; }
                    let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
                    if matches!(status.work, WorkKind::Select | WorkKind::Catalog) {
                        if !matches!(jobs.try_recv(), Ok(Job::Select(_, _) | Job::QueueStep(_) | Job::Save { .. } | Job::Search(_) | Job::Collection | Job::LibraryProbe { .. } | Job::Library(_) | Job::Page(_))) { invariant_diagnostic("logout_queued_job"); }
                    }
                    status.control_queued=false;status.work=WorkKind::Logout;status.busy=true;status.queue.disarm();
                    status.clear();status.phase="signing_out";Job::Logout
                } else {
                    apply_control(command,player.as_ref(),&state,&counts,&stopping,&control,budget).await?;
                    if matches!(command.kind,ControlKind::Stop) {
                        // A SELECT accepted but not yet polled can be canceled without
                        // sending a native load or inventing a Stopped confirmation.
                        if state.lock().unwrap_or_else(|e|e.into_inner()).work==WorkKind::Select {
                            if !matches!(jobs.try_recv(),Ok(Job::Select(_, _) | Job::QueueStep(_))) { invariant_diagnostic("stop_queued_job"); }
                            let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
                            status.busy=false;status.load_queued=false;status.work=WorkKind::None;
                        }
                    }
                    continue;
                }
            },
            _=async{if let Some(d)=budget{tokio::time::sleep_until(d).await}else{std::future::pending::<()>().await}}=>break,
            job=jobs.recv()=>match job{Some(job)=>job,None=>break},
            ticket=async {
                if let Some(ticket)=queue_actor::natural(&state,false) {return Some(ticket);}
                // Recovery/work/control state can change without a Player event.
                tokio::select! {
                    _=playback_change(&mut playback_changed)=>{},
                    _=tokio::time::sleep(Duration::from_secs(1))=>{},
                }
                queue_actor::natural(&state,false)
            }=>{if let Some(ticket)=ticket{Job::QueueStep(ticket)}else{continue;}},
        };
        if let Job::Authorize(id) = job {
            // Logout consumed its owner; re-acquire/validate empty storage before a fresh grant.
            let mut erased=false;
            if store.is_none() {
                let erase=state.lock().unwrap_or_else(|e|e.into_inner()).refused_grant;
                let opened = owned_fs(move||{
                    if erase {Vault::erase(crate::service_config::vault_dir())?;}
                    open_store()
                }).await?;
                match opened.value {
                    Ok((vault, None)) if !opened.uncertain => {store=Some(vault);erased=erase;},
                    _ => {
                        recovery(&state, &counts, "restore_failed");
                        continue;
                    }
                }
            }
            if *stopping.borrow() {
                break;
            }
            let vault = store
                .take()
                .ok_or_else(|| Failure::new("enrollment_vault", 13))?;
            let erase=!erased && state.lock().unwrap_or_else(|e|e.into_inner()).refused_grant;
            let validated = owned_fs(move || {
                if erase {vault.remove()?;return open_store().map(|(vault,_)|vault);}
                validated_empty(vault)
            }).await?;
            match validated.value {
                Ok(vault) if !validated.uncertain => {
                    store = Some(vault);
                    state.lock().unwrap_or_else(|e|e.into_inner()).refused_grant=false;
                    if let Some(context)=&context { context.explicit_authorize(); }
                },
                _ => {
                    recovery(&state, &counts, "restore_failed");
                    continue;
                }
            }
            if *stopping.borrow() {
                break;
            }
            let attempt_fixture=fixture;
            #[cfg(test)]
            let attempt_fixture=attempt_fixture || context.as_ref().is_some_and(|c|c.fixture.is_some());
            let result = attempt(attempt_fixture, scenario, id, &state, &counts, &stopping, &control).await;
            if *stopping.borrow() {
                break;
            }
            match result {
                Ok(auth) => {
                    if let Some(c)=&context {c.mark_authenticated();}
                    counts
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .authenticated = !fixture;
                    budget = authenticated_budget(fixture);
                    // Recheck cancellation under the same state lock used by the control lane.
                    {
                        let mut status = state.lock().unwrap_or_else(|e| e.into_inner());
                        if status.authorization.id != id || *control.borrow() == Some(id) {
                            status.auth_phase("canceled", false);
                            { let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner()); counts.cancellations_completed = counts.cancellations_completed.saturating_add(1); }
                            budget = None;
                            drop(auth);
                            continue;
                        }
                        status.auth_phase("saving", true);
                        status.enrollment_allowed = false;
                    }
                    let vault = store
                        .take()
                        .ok_or_else(|| Failure::new("enrollment_vault", 13))?;
                    let committed = owned_fs(move || {
                        if fixture {
                            std::thread::sleep(Duration::from_millis(250));
                        }
                        let commit = vault.save(&auth.payload)?;
                        Ok((vault, auth, commit))
                    })
                    .await?;
                    match committed.value {
                        Ok((vault, auth, commit))
                            if commit == Commit::Durable
                                && !committed.uncertain
                                && scenario != Scenario::SaveUnconfirmed =>
                        {
                            filter_cache.clear();
                            owner = Some(Owner { auth, vault });
                            let mut status = state.lock().unwrap_or_else(|e| e.into_inner());
                            status.artwork.reset();status.lyrics.reset();status.active_session=owner.as_ref().and_then(|o|o.auth.session.as_ref().map(|s|s.0.clone()));
                            status.queue.session_reset();status.recent.clear();
                            status.grant_present = true;
                            status.auth_phase("complete", false);
                            status.phase = "ready";
                            let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
                            counts.enrollments_completed = counts.enrollments_completed.saturating_add(1);
                            counts.authenticated = !fixture;
                            counts.vault_commit_durable = true;
                        }
                        Ok((vault, auth, _)) => {
                            store = Some(vault);
                            drop(auth);
                            recovery(&state, &counts, "save_unconfirmed");
                        }
                        Err(_) => recovery(&state, &counts, "save_unconfirmed"),
                    }
                }
                Err(error) => {
                    let name = if *control.borrow() == Some(id) || error.kind == 1 {
                        "canceled"
                    } else if error.phase == "device_poll" && error.kind == 4 {
                        "expired"
                    } else if error.phase == "device_poll" && error.kind == 7 {
                        "denied"
                    } else {
                        "error"
                    };
                    let mut status = state.lock().unwrap_or_else(|e| e.into_inner());
                    status.auth_phase(name, false);
                    if name == "canceled" {
                        { let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner()); counts.cancellations_completed = counts.cancellations_completed.saturating_add(1); }
                    }
                    if name == "error" {
                        status.error = Some("authorization_failed");
                    }
                }
            }
            continue;
        }
        let mut cancel = cancellation(stopping.clone(), control.clone(), 0, budget);
        let mut job = job;
        let mut pending_window = None;
        let mut pending_library = None;
        if matches!(job,Job::Search(_) | Job::Collection | Job::Page(_)) {drop(library_browser.take());}
        let operation: Result<Operation<Option<Vec<Row>>>> = match &job {
            Job::Seek => {
                let result=during(lyrics_seek::run_seek(player.as_ref(),&state,&mut cancel),true,player.as_ref(),
                    &state,&counts,&mut playback_controls,&stopping,&control,budget).await;
                match result {
                    Ok(Operation::Logout)=>Ok(Operation::Logout),
                    Ok(Operation::Complete(()))=>continue,
                    other=>{
                        let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
                        status.seek_target=None;status.busy=false;status.work=WorkKind::None;
                        if let Err(error)=other {playback_failure_diagnostic(&error);status.playback_failed_with(&error);}
                        continue;
                    }
                }
            },
            Job::Save { generation,uri,saved } => {
                let result=if let Some(Owner {auth:Authenticated {session:Some(session),..},..})=&owner {
                    during(catalog::collection::save(&session.0,uri,*saved,&mut cancel),false,player.as_ref(),
                        &state,&counts,&mut playback_controls,&stopping,&control,budget).await
                } else {Err(Failure::new("collection_unavailable",9))};
                queue_actor::save_finished(&state,*generation,uri,*saved,&result);
                // A like/unlike changes Liked Songs: the next Liked filter must rescan, never serve the cached snapshot.
                filter_cache.forget(catalog::library_browser::FilterRoot::Liked);
                // A collection failure never tears down playback, auth or the browser.
                match result {Ok(Operation::Logout)=>Ok(Operation::Logout),_=>Ok(Operation::Complete(None))}
            }
            Job::QueueStep(ticket)=>{
                let result=during(queue_actor::run(*ticket,player.as_ref(),&state,&mut cancel),true,player.as_ref(),
                    &state,&counts,&mut playback_controls,&stopping,&control,budget).await;
                queue_actor::finish(&state,&result);
                // Queue failures are contained separately; catalog/auth remain intact.
                match result {Ok(Operation::Logout)=>Ok(Operation::Logout),_=>Ok(Operation::Complete(None))}
            }
            Job::Library(library) => {
                drop(pager.take());
                if let Some(Owner {auth:Authenticated {session:Some(session),..},..})=&owner {
                    during(async {
                        if library.action == catalog::library_browser::Action::Recent {
                            if session.0.is_invalid() {return Err(Failure::new("library_browser",9));}
                            let history = state.lock().unwrap_or_else(|e|e.into_inner()).recent.clone();
                            catalog::library_browser::Browser::recent(&session.0.username(), &history)
                        } else {
                            catalog::library_browser::native_cached(&session.0,library.action.clone(),library_browser.as_ref(),&mut cancel,&mut filter_cache).await
                        }
                    },
                        false,player.as_ref(),&state,&counts,&mut playback_controls,&stopping,&control,budget).await
                        .map(|operation|match operation {
                            Operation::Complete(browser)=>{
                                let rows=browser.tracks().into_iter().map(Row::from).collect();
                                pending_library=Some(browser);Operation::Complete(Some(rows))
                            },Operation::Stopped=>Operation::Stopped,Operation::Logout=>Operation::Logout,
                        })
                } else {Err(Failure::new("library_browser",9))}
            }
            Job::LibraryProbe { instance, generation } => {
                if let Some(Owner { auth: Authenticated { session: Some(session), .. }, .. }) = &owner {
                    let operation = async { Ok(catalog::library_probe::run(&session.0, &mut cancel).await) };
                    during(operation, false, player.as_ref(), &state, &counts, &mut playback_controls,
                        &stopping, &control, budget).await.and_then(|result| match result {
                        Operation::Complete(report) => {
                            let current = state.lock().unwrap_or_else(|e| e.into_inner());
                            if current.mutations_closed || current.instance != *instance || current.generation != *generation {
                                return Err(Failure::new("library_probe_stale", 9));
                            }
                            // Fixed schema: numeric/boolean probe fields only; no titles, URIs, account or tokens.
                            librespot_core::disc_eprintln!("{}", json!({"event":"disc_library_probe_v1","generation":generation,"report":report}));
                            Ok(Operation::Complete(None))
                        },
                        Operation::Stopped => Ok(Operation::Stopped),
                        Operation::Logout => Ok(Operation::Logout),
                    })
                } else { Err(Failure::new("library_probe", 9)) }
            }
            Job::Page(page) => {
                if let Some(f)=context.as_ref().and_then(|c|c.fixture.as_ref()) {
                    let mut f=f.lock().unwrap_or_else(|e|e.into_inner());
                    f.paging_jobs_polled=f.paging_jobs_polled.checked_add(1).ok_or_else(||Failure::new("catalog_paging_fixture",8))?;
                }
                if page.previous_generation.is_none(){drop(pager.take());}
                let generated=context.as_ref().and_then(|c|c.fixture.as_ref()).is_some_and(|f|f.lock().unwrap_or_else(|e|e.into_inner()).paging);
                let result=if generated {
                    let delay=context.as_ref().and_then(|c|c.fixture.as_ref()).unwrap().lock().unwrap_or_else(|e|e.into_inner()).paging_delay;
                    generated_catalog.delay=delay;
                    generated_catalog.empty=matches!(&page.root,catalog::paging::Root::Search(query) if query=="no-match");
                    during(catalog::paging::generated(&mut generated_catalog,page.root.clone(),page.instance.clone(),page.generation,
                        pager.as_ref(),page.previous_generation,page.offset,&mut cancel),false,player.as_ref(),&state,&counts,&mut playback_controls,&stopping,&control,budget).await
                } else if let Some(Owner{auth:Authenticated{session:Some(session),..},..})=&owner {
                    during(catalog::paging::native(&session.0,page.root.clone(),page.instance.clone(),page.generation,
                        pager.as_ref(),page.previous_generation,page.offset,&mut cancel),false,player.as_ref(),&state,&counts,&mut playback_controls,&stopping,&control,budget).await
                } else {Err(Failure::new("catalog_paging",9))};
                result.map(|operation|match operation {
                    Operation::Complete(window)=>{
                        let geometry=window.pager.root_geometry();
                        pending_window=Some((window.pager,window.offset,window.has_more,window.native_next_link_body_validated,geometry));
                        Operation::Complete(Some(window.rows.into_iter().map(Row::from).collect()))
                    },Operation::Stopped=>Operation::Stopped,Operation::Logout=>Operation::Logout,
                })
            }
            Job::Search(query) => {
                if fixture || context.as_ref().is_some_and(|c|c.fixture.is_some()) {
                    during(fixture_rows(true, &mut cancel), false, player.as_ref(), &state, &counts, &mut playback_controls, &stopping, &control, budget).await.map(|o|match o {Operation::Complete(r)=>Operation::Complete(Some(r)),Operation::Stopped=>Operation::Stopped,Operation::Logout=>Operation::Logout})
                } else if let Some(Owner {
                    auth:
                        Authenticated {
                            session: Some(session),
                            ..
                        },
                    ..
                }) = &owner
                {
                    during(catalog::search(&session.0, query, &mut cancel),false,player.as_ref(),&state,&counts,&mut playback_controls,&stopping,&control,budget)
                        .await.map(|o| match o { Operation::Complete(rows)=>Operation::Complete(Some(rows.into_iter().map(Row::from).collect())),Operation::Stopped=>Operation::Stopped,Operation::Logout=>Operation::Logout })
                } else {
                    Err(Failure::new("enrollment", 9))
                }
            }
            Job::Collection => {
                if fixture || context.as_ref().is_some_and(|c|c.fixture.is_some()) {
                    during(fixture_rows(false, &mut cancel), false, player.as_ref(), &state, &counts, &mut playback_controls, &stopping, &control, budget).await.map(|o|match o {Operation::Complete(r)=>Operation::Complete(Some(r)),Operation::Stopped=>Operation::Stopped,Operation::Logout=>Operation::Logout})
                } else if let Some(Owner {
                    auth:
                        Authenticated {
                            session: Some(session),
                            ..
                        },
                    ..
                }) = &owner
                {
                    during(catalog::collection(&session.0, &mut cancel),false,player.as_ref(),&state,&counts,&mut playback_controls,&stopping,&control,budget)
                        .await.map(|o| match o { Operation::Complete(rows)=>Operation::Complete(Some(rows.into_iter().map(Row::from).collect())),Operation::Stopped=>Operation::Stopped,Operation::Logout=>Operation::Logout })
                } else {
                    Err(Failure::new("enrollment", 9))
                }
            }
            Job::Select(uri, index) => async {
                let select_started=std::time::Instant::now();
                if context.as_ref().and_then(|c|c.fixture.as_ref()).is_some_and(|f|f.lock().unwrap_or_else(|e|e.into_inner()).paging) {
                    // Explicit fixture-only pending selection: exercise actual
                    // row/generation admission and owned Stop cancellation,
                    // without pretending to authenticate or decode a track.
                    let f=context.as_ref().and_then(|c|c.fixture.as_ref()).unwrap();
                    f.lock().unwrap_or_else(|e|e.into_inner()).paging_selected=Some((uri.clone(),*index));
                    during(std::future::pending::<Result<()>>(),true,player.as_ref(),&state,&counts,&mut playback_controls,&stopping,&control,budget)
                        .await.map(|o|match o{Operation::Complete(())=>Operation::Complete(None),Operation::Stopped=>Operation::Stopped,Operation::Logout=>Operation::Logout})
                } else {
                if state.lock().unwrap_or_else(|e|e.into_inner()).queue.enabled {
                    if let Some(retained)=player.as_ref() {
                        let view=retained.handle().snapshot()?;
                        if !view.failed&&matches!(view.phase,"playing"|"paused") {
                            let stopped=during(retained.stop(&mut cancel),true,Some(retained),&state,&counts,
                                &mut playback_controls,&stopping,&control,budget).await;
                            if !matches!(stopped,Ok(Operation::Complete(()))) {
                                return stopped.map(|o|match o{Operation::Complete(())=>Operation::Complete(None),Operation::Stopped=>Operation::Stopped,Operation::Logout=>Operation::Logout});
                            }
                        }
                    }
                }
                let stop_ms=select_started.elapsed().as_millis()as u64;
                let prepared=during(crate::bounded("audio_retry",22,async {
                    if let Some(retained)=player.as_mut() {
                        if retained.handle().snapshot()?.failed {
                            retained.retire_playback().await?;
                            let view=retained.handle().snapshot()?;
                            if !view.join_complete || view.sink_running {return Err(Failure::new("playback_cleanup",13));}
                            let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
                            status.playback=view;status.playback_handle=None;
                            drop(status);player.take();
                        }
                    }
                    crate::managed_audio::ensure_available().await
                },&mut cancel),true,None,&state,&counts,&mut playback_controls,&stopping,&control,budget).await;
                if !matches!(prepared,Ok(Operation::Complete(()))) {
                    prepared.map(|o|match o {Operation::Complete(())=>Operation::Complete(None),Operation::Stopped=>Operation::Stopped,Operation::Logout=>Operation::Logout})
                } else {
                if !scratch_prepared { if crate::service_config::persistent() {crate::service_config::prepare_scratch()?;} else {playback::prepare_scratch()?;} scratch_prepared=true; }
                if player.is_none() {
                    let session=if fixture { fixture_session=Some(memory_session(config(None)?)?); fixture_session.as_ref().unwrap().0.clone() }
                        else if let Some(Owner {auth:Authenticated {session:Some(session),..},..})=&owner {session.0.clone()}
                        else {return Err(Failure::new("enrollment",9));};
                    let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
                    if status.control_queued || status.mutations_closed || *stopping.borrow() {
                        return Err(Failure::new("audio_retry",1));
                    }
                    let retained=ResidentPlayer::new_after(session,status.playback.generation)?;
                    status.playback_handle=Some(retained.handle());
                    player=Some(retained);
                }
                let retained=player.as_ref().unwrap();
                // Retirement may have cleared the old generation's artwork.
                // Re-arm against this positively installed owner before Load.
                {let before=retained.handle().snapshot()?.generation;
                    queue_actor::rearm_selection_art(&mut state.lock().unwrap_or_else(|e|e.into_inner()),*index,before)?;}
                let mut membership=None;
                let result=if fixture || context.as_ref().is_some_and(|c|c.fixture.is_some()) {
                    during(retained.select_fixture_no_preflight(uri,&mut cancel),true,Some(retained),&state,&counts,&mut playback_controls,&stopping,&control,budget).await
                } else {
                    during(async {
                        let session=state.lock().unwrap_or_else(|e|e.into_inner()).active_session.clone();
                        let queue_enabled=state.lock().unwrap_or_else(|e|e.into_inner()).queue.enabled;
                        let lookup=async {
                            let mut never:Cancellation=Box::pin(std::future::pending());
                            if queue_enabled {if let Some(session)=session {return catalog::collection::contains(&session,uri,&mut never).await.ok();}}
                            None
                        };
                        let mut selection_cancel:Cancellation=Box::pin(std::future::pending());
                        membership=playback::select_with_lookup(retained.select_at(uri,&mut selection_cancel,select_started,stop_ms),lookup,&mut cancel).await?;
                        Ok(())
                    },true,Some(retained),&state,&counts,&mut playback_controls,&stopping,&control,budget).await
                };
                if let Ok(Operation::Complete(()))=&result {
                    let view=retained.handle().snapshot()?;
                    if fixture || view.failed || view.phase!="playing" || !view.sink_running || view.pcm_samples==0 || view.control_pending {
                        return Err(Failure::new("resident_playback",9));
                    }
                    record_playback(&counts,&view);
                    {let mut status=state.lock().unwrap_or_else(|e|e.into_inner());status.playback=view;
                        if let Some(row) = status.tracks.get(*index as usize).cloned() {
                            queue_actor::remember(&mut status, catalog::CatalogRow { art:row.art, uri:row.uri, title:row.title, artist:row.artist, duration_ms:row.duration_ms });
                        }
                        if queue_actor::seed(&mut status,*index,library_browser.as_ref(),pager.as_ref()).is_err(){status.queue.reset();status.queue.error=Some("queue_unavailable");}
                        else {queue_actor::membership(&mut status,view.generation,membership);}}
                    let mut counts=counts.lock().unwrap_or_else(|e|e.into_inner());
                    counts.selected_index=Some(*index);counts.selections_completed = counts.selections_completed.saturating_add(1);counts.playback_started=true;
                }
                result.map(|o|match o { Operation::Complete(())=>Operation::Complete(None),Operation::Stopped=>Operation::Stopped,Operation::Logout=>Operation::Logout })
                }
                }
            }.await,
            Job::Pause | Job::Resume | Job::Stop => Err(Failure::new("resident_playback",9)),
            Job::Logout => Ok(Operation::Logout),
            Job::Authorize(_) => {invariant_diagnostic("unexpected_authorize");Err(Failure::new("enrollment",9))},
        };
        let result: Result<Option<Vec<Row>>> = match operation {
            Ok(Operation::Complete(rows))=>Ok(rows),
            Ok(Operation::Stopped)=>Ok(None),
            Ok(Operation::Logout)=>{
                filter_cache.clear();
                job=Job::Logout;
                drop(pager.take());
                drop(library_browser.take());
                async {
                {let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
                    status.active_session=None;status.lyrics.reset();status.artwork.reset();status.queue.session_reset();status.recent.clear();status.native_next_link_body_validated=false;status.catalog_geometry=None;}
                artwork_join(&state).await;
                if let Some(retained) = player.as_mut() {
                    let closed=retained.close().await;
                    #[cfg(test)]
                    if context.as_ref().is_some_and(|c|c.fixture.as_ref().is_some_and(|f|std::mem::take(&mut f.lock().unwrap().logout_close_timeout))) {
                        return Err(Failure::new("playback_cleanup",4));
                    }
                    closed?;
                    let view = retained.handle().snapshot()?;
                    if !view.join_complete || view.sink_running { return Err(Failure::new("resident_playback", 13)); }
                    record_playback(&counts, &view);
                    // Retain the definitive joined observation even if no STATUS
                    // exchange happens between Player close and handle removal.
                    state.lock().unwrap_or_else(|e|e.into_inner()).playback = view;
                }
                drop(player.take());
                drop(fixture_session.take());
                if let Some(existing) = owner.take() {
                    let Owner { auth, vault } = existing;
                    drop(auth);
                    store = Some(vault);
                }
                let fail_erase=false;
                #[cfg(test)]
                let fail_erase=context.as_ref().is_some_and(|c|c.fixture.as_ref().is_some_and(|f|std::mem::take(&mut f.lock().unwrap().erase_failure)));
                if let Some(vault) = store.take() {
                    let erased = owned_fs(move || if fail_erase {Err(VaultError::Sync)}else{vault.remove()}).await?;
                    if erased.value.is_ok() && !erased.uncertain {
                        logout_erased=true;
                        Ok(None)
                    } else {
                        Err(Failure::new("enrollment_vault", 13))
                    }
                } else {
                    let erased=owned_fs(move||if fail_erase {Err(VaultError::Sync)}else{Vault::erase(crate::service_config::vault_dir())}).await?;
                    if erased.value.is_ok() && !erased.uncertain {logout_erased=true;Ok(None)}
                    else {Err(Failure::new("enrollment_vault",13))}
                }
                }.await
            }
            Err(error)=>Err(error),
        };
        if context.as_ref().is_some_and(|c|c.observe_invalid(&state)) || *stopping.borrow() {
            break;
        }
        let mut status = state.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(test)]
        if matches!(job,Job::Page(_)) && context.as_ref().and_then(|c|c.fixture.as_ref())
            .is_some_and(|f|std::mem::take(&mut f.lock().unwrap().missing_page_result)) {
            pending_window=None;
        }
        if result.is_ok() && contain_publication_invariant(&mut status,&job,pending_library.is_some(),pending_window.is_some()) {
            continue;
        }
        status.busy = false;
        status.load_queued = false;
        status.work = WorkKind::None;
        match result {
            Ok(rows) => {
                if let Job::Library(_)=&job {
                    let Some(browser)=pending_library.take() else {continue;};
                    let (images,context)=browser.artwork();status.library_art=images;status.context_art=context;
                    status.library=Some(browser.view());status.offset=browser.offset();status.has_more=browser.has_more();
                    status.query.clear();status.error=None;
                    if let Some(mut restored) = browser.liked_root() {
                        restored.rebind(&status.instance, status.generation);
                        pager=Some(restored);status.library=None;status.paging_root=Some(catalog::paging::Root::Collection);
                        status.paging_qualified=true;library_browser=None;
                    } else {library_browser=Some(browser);}
                }
                if let Job::Page(_)=&job {
                    let Some((next,offset,has_more,native_next_link_body_validated,geometry))=pending_window.take() else {continue;};
                    pager=Some(next);status.offset=offset;status.has_more=has_more;status.paging_qualified=true;
                    status.native_next_link_body_validated=native_next_link_body_validated;status.catalog_geometry=geometry;
                }
                if let Some(rows) = rows {
                    status.tracks = rows;
                    status.phase = "ready";
                }
                let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
                match job {
                    Job::Page(page) => match page.root {
                        catalog::paging::Root::Search(query)=>{status.query=query;counts.searches_completed=counts.searches_completed.saturating_add(1);},
                        catalog::paging::Root::Collection=>counts.collections_completed=counts.collections_completed.saturating_add(1),
                    },
                    Job::Search(query) => {
                        status.query = query;
                        counts.searches_completed = counts.searches_completed.saturating_add(1);
                    }
                    Job::Collection => counts.collections_completed = counts.collections_completed.saturating_add(1),
                    Job::Select(_, _) | Job::Pause | Job::Resume | Job::Stop => {}
                    Job::Logout => {
                        status.playback_handle = None;
                        status.grant_present = false;
                        status.authorization.id = 0;
                        status.auth_phase("idle", false);
                        status.phase = "signed_out";
                        status.enrollment_allowed = true;
                        status.refused_grant=false;
                        counts.logout_completed = true;
                        if let Some(context)=&context {context.reset_after_logout();}
                        budget = None;
                    }
                    _ => {}
                }
            }
            Err(error) => {
                if matches!(job,Job::Seek | Job::Select(_,_) | Job::Pause | Job::Resume | Job::Stop) {
                    playback_failure_diagnostic(&error);status.playback_failed_with(&error);
                    counts.lock().unwrap_or_else(|e|e.into_inner()).failed=true;
                    continue;
                }
                if matches!(job,Job::Logout) {
                    // A close deadline transfers unfinished cleanup to the reaper.
                    // Keep the vault available for an erase/re-pair retry.
                    drop(player.take());drop(fixture_session.take());
                    if let Some(Owner{auth,vault})=owner.take(){drop(auth);store=Some(vault);}
                    status.clear();status.auth_phase("error",false);status.phase="signed_out";
                    status.grant_present=false;status.enrollment_allowed=true;status.refused_grant=true;
                    status.error=Some("logout_failed");status.playback_handle=None;status.control_queued=false;
                    if let Some(c)=&context {c.reset_after_logout();}
                    continue;
                }
                drop(pager.take());
                if matches!(job,Job::Library(_)) {
                    // No partial page commits. Keep last successful browser for Retry/Previous/Back.
                    status.phase="error";
                    status.error=Some(match error.phase {"library_changed"=>"library_changed","library_limit"=>"library_limit",_=>"library_unavailable"});
                    continue;
                }
                drop(library_browser.take());
                counts.lock().unwrap_or_else(|e| e.into_inner()).failed = true;
                status.clear();
                status.phase = "error";
                status.error = Some("operation_failed");
                if matches!(job, Job::Logout | Job::Select(_, _) | Job::Pause | Job::Resume | Job::Stop) {
                    status.grant_present = false;
                    status.authorization.phase = "error";
                    status.enrollment_allowed = false;
                    return Err(error);
                }
            }
        }
    }
        Ok(())
    }.await;
    if let Some(context)=&context { context.observe_invalid(&state); }
    {let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
        status.active_session=None;status.lyrics.reset();status.artwork.reset();status.native_next_link_body_validated=false;status.catalog_geometry=None;}
                artwork_join(&state).await;
    if let Some(context)=&context {context.fixture_shutdown_hold().await;}
    let invalidated=context.as_ref().is_some_and(|c|c.invalidating());
    if invalidated && context.as_ref().is_some_and(|c|c.fixture.as_ref().is_some_and(|f|f.lock().unwrap_or_else(|e|e.into_inner()).latch_invalid_failure)) {
        if let Some(player)=player.as_ref(){player.fixture_latch_invalid_failure()?;}
    }
    if invalidated {
        while let Ok(command)=playback_controls.try_recv() {
            if matches!(command.kind,ControlKind::Logout) { context.as_ref().unwrap().request_logout(); }
        }
        while let Ok(job)=jobs.try_recv() {
            if matches!(job,Job::Logout) { context.as_ref().unwrap().request_logout(); }
        }
        state.lock().unwrap_or_else(|e|e.into_inner()).control_queued=false;
    }
    let cleanup = if let Some(player) = player.as_mut() {
        let output_failed=player.output_failed().unwrap_or(true);
        let joined = if invalidated { player.close_invalidated().await } else { player.close().await };
        #[cfg(test)]
        let joined=if invalidated && context.as_ref().is_some_and(|c|c.fixture.as_ref().is_some_and(|f|f.lock().unwrap().close_timeout)) {
            Err(Failure::new("playback_cleanup",4))
        }else{joined};

        let observed = match player.handle().snapshot() {
            Ok(view) => {
                if !invalidated { record_playback(&counts, &view); }
                if invalidated {
                    if let Some(f)=context.as_ref().and_then(|c|c.fixture.as_ref()) {
                        f.lock().unwrap_or_else(|e|e.into_inner()).joined_samples=Some(view.pcm_samples);
                    }
                }
                state.lock().unwrap_or_else(|e|e.into_inner()).playback=view.clone();
                if view.join_complete && !view.sink_running {
                    Ok(())
                } else {
                    Err(Failure::new("resident_playback", 13))
                }
            }
            Err(error) => {
                counts.lock().unwrap_or_else(|e| e.into_inner()).failed = true;
                Err(error)
            }
        };
        let outcome=joined.and(observed);
        if invalidated && (output_failed || outcome.is_err()) {
            let c=context.as_ref().unwrap();
            let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
            c.fail_resume(&mut status);status.playback_handle=None;
            playback_failure_diagnostic(&Failure::new("session_recovery_helper",13));
            Ok(())
        } else {outcome}
    } else {
        Ok(())
    };
    drop(player);
    drop(fixture_session);
    cleanup?;
    if let Some(context)=context.as_ref() {
        let clean_invalid_result=invalidated && (result.is_ok() || result.as_ref().is_err_and(|e|e.kind==1));
        // Accepted Logout outranks shutdown after the old owners are joined.
        // Shutdown suppresses retries; it does not revoke an admitted erase.
        if context.logout() {
                let vault=if let Some(Owner {auth,vault})=owner.take() {drop(auth);Some(vault)}else{store.take()};
                drop(retry_payload.take());
                if !logout_erased {
                let vault=vault.ok_or_else(||Failure::new("session_recovery_handoff",13))?;
                let fixture=context.fixture.clone();
                let erased=owned_fs(move||{
                    if let Some(f)=&fixture {
                        let signal={let mut f=f.lock().unwrap_or_else(|e|e.into_inner());f.erase_started=true;f.signal_erase};
                        if signal {unsafe{libc::kill(libc::getpid(),libc::SIGTERM);};std::thread::sleep(Duration::from_millis(25));}
                    }
                    let result=vault.remove();
                    if let Some(f)=&fixture {f.lock().unwrap_or_else(|e|e.into_inner()).erase_finished=true;}
                    result
                }).await?;
                if erased.uncertain || erased.value.is_err() {
                    context.reset_after_logout();
                    recovery(&state,&counts,"restore_failed");
                    {let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
                        status.phase="signed_out";status.error=Some("logout_failed");}

                    if *context.global_stop.borrow(){return Err(Failure::new("enrollment_vault",13));}
                    return Ok(true);
                }
                }
                {
                    let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
                    status.playback_handle=None;status.clear();status.grant_present=false;
                    status.authorization.id=0;status.auth_phase("idle",false);status.phase="signed_out";status.enrollment_allowed=true;status.refused_grant=false;
                }
                counts.lock().unwrap_or_else(|e|e.into_inner()).logout_completed=true;
                context.reset_after_logout();
                if *context.global_stop.borrow() || state.lock().unwrap_or_else(|e|e.into_inner()).mutations_closed {return Ok(false);}
                return Ok(true);
        }
        if (clean_invalid_result || context.retry()) && !*context.global_stop.borrow() {
            let retained=if let Some(Owner {auth,vault})=owner.take() {
                let Authenticated {session,payload}=auth;drop(session);Some(epoch_recovery::Held{vault,payload})
            } else if let (Some(vault),Some(payload))=(store.take(),retry_payload.take()) {
                Some(epoch_recovery::Held{vault,payload})
            } else {None};
            let held=retained.ok_or_else(||Failure::new("session_recovery_handoff",13))?;
            if let Some(f)=&context.fixture { if invalidated { f.lock().unwrap_or_else(|e|e.into_inner()).joins+=1; } }
            context.handoff(held);
            return Ok(false);
        }
    }
    drop(owner);drop(store);
    result.map(|_|false)
}
fn transient_accept(error:&std::io::Error)->bool {
    matches!(error.raw_os_error(),Some(libc::EMFILE|libc::ENOMEM|libc::ENOBUFS|libc::ECONNABORTED|libc::EINTR))
        || error.kind()==std::io::ErrorKind::Interrupted
}
fn accept_diagnostic(error:&std::io::Error) {
    librespot_core::disc_eprintln!("{{\"event\":\"disc_accept_retry_v1\",\"errno\":{}}}",error.raw_os_error().unwrap_or(0));
}
fn playback_failure_diagnostic(error:&Failure) {
    if std::env::var_os("DISC_PLAYBACK_DIAGNOSTIC").as_deref()!=Some(std::ffi::OsStr::new("1")){return;}
    librespot_core::disc_eprintln!("{{\"event\":\"disc_playback_contained_v1\",\"kind\":{},\"phase\":\"{}\"}}",error.kind,error.phase);
}
fn recovery(state: &Shared, counts: &Counters, reason: &'static str) {
    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
    state.clear();
    state.grant_present = false;
    state.enrollment_allowed = true;
    state.refused_grant=true;
    state.auth_phase(
        if reason == "save_unconfirmed" {
            "save_unconfirmed"
        } else {
            "error"
        },
        false,
    );
    if state.authorization.id == 0 {
        state.authorization.phase = "idle";
    }
    state.error = Some(if reason == "save_unconfirmed" {
        "vault_unconfirmed"
    } else {
        "vault_failed"
    });
    let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
    counts.failed = true;
    counts.save_unconfirmed = reason == "save_unconfirmed";
    if counts.save_unconfirmed {
        counts.vault_commit_durable = false;
    }
}
async fn fixture_rows(search: bool, cancel: &mut Cancellation) -> Result<Vec<Row>> {
    crate::bounded(
        "catalog_fixture",
        4,
        async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok((0..5)
                .map(|index| Row {
                    art: Default::default(),
                    uri: if search && index == 3 {
                        "spotify:track:14XWXWv5FoCbFzLksawpEe".into()
                    } else {
                        format!(
                            "spotify:track:{}",
                            librespot_core::SpotifyId {
                                id: if search { index + 1 } else { index + 11 }
                            }
                            .to_base62()
                            .unwrap()
                        )
                    },
                    title: format!("Synthetic track {index}"),
                    artist: "Synthetic artist".into(),
                    duration_ms: None,
                })
                .collect())
        },
        cancel,
    )
    .await
}
fn summary(fixture: bool, result: &Result<()>, counts: &Counters) -> Value {
    let s = counts.lock().unwrap_or_else(|e| e.into_inner());
    let success = result.is_ok()
        && !s.failed
        && s.checks > 0
        && (fixture
            || (s.authenticated
                && s.vault_commit_durable
                && s.enrollments_completed.saturating_add(s.restores_completed) > 0));
    json!({"event":if crate::service_config::persistent(){"resident_service_summary"}else{"qualification_enrollment_summary"},"success":success,"fixture_only":fixture,"checks":s.checks,
        "authorize_requests":s.authorize_requests,"poll_requests":s.poll_requests,"slow_downs":s.slow_downs,
        "cancellations_completed":s.cancellations_completed,"enrollments_completed":s.enrollments_completed,"restores_completed":s.restores_completed,
        "authenticated":s.authenticated,"vault_loaded":s.vault_loaded,"vault_commit_durable":s.vault_commit_durable,
        "enrollment_completed":s.enrollments_completed>0,"restore_completed":s.restores_completed>0,"logout_completed":s.logout_completed,"save_unconfirmed":s.save_unconfirmed,
        "searches_completed":s.searches_completed,"collections_completed":s.collections_completed,"selections_completed":s.selections_completed,
        "selected_index":s.selected_index.map_or(5,|i|i),"pcm_qualified":false,"pcm_samples":0,
        "pcm_bytes":0,"pcm_nonzero_samples":0,"playback_started":s.playback_started,
        "playback_join_complete":s.playback_join_complete,"pcm_samples_numeric":s.pcm_samples_numeric,"account_binding_qualified":false,
        "account_content_exposed":false,"paging_qualified":false,"pcm_files":false,"speaker_output":false,"hardware_actions":0,
        "oauth_tokens_persisted":false,"credential_bytes_exposed":false,"private_export_attempted":false})
}
pub(super) async fn run_interrupt_fixture() -> Result<()> {
    run(true).await
}
pub(super) async fn session_recovery_fixture_checks() -> Result<Value> { recovery_fixtures::checks().await }
pub(super) async fn catalog_paging_fixture_checks() -> Result<Value> { paging_fixtures::checks().await }
pub(super) async fn logout_state_fixture_checks() -> Result<Value> { paging_fixtures::logout_state_checks().await }
pub(super) async fn run(fixture: bool) -> Result<()> {
    let counts = Arc::new(Mutex::new(Stats::default()));
    let result = if !fixture && crate::service_config::persistent() { run_persistent(counts.clone(),None).await } else { run_inner(fixture, counts.clone()).await };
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
                if handlers.len()<4{let s=state.clone();let j=sender.clone();let c=cancel.clone();let n=counts.clone();let p=control_sender.clone();handlers.spawn(async move{handle(stream,s,j,p,c,n).await;});}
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

pub(super) fn completion_wire_fixture_checks() -> Result<u32> {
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
        s.mutations_closed = true;s.jobs = MAX_JOBS;s.busy = true;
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
        check(completion_parse_error(raw)==Some(completion_reply(Err("invalid_request"))))?;
    }
    check(completion_parse_error(br#"{"v":7,"command":"status","unknown":1}"#).is_none())?;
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

pub(super) async fn playback_wire_fixture_checks() -> Result<u32> {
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
    recovery(&state, &counts, "save_unconfirmed");
    check(
        dispatch(
            request(json!({"v":7,"command":"authorize","instance_id":instance}))?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "recovery_required",
    )?;
    check(
        dispatch(
            request(json!({"v":7,"command":"logout","instance_id":instance,"generation":0}))?,
            &state,
            &jobs,
            &playback_controls,
            &cancel,
            &counts,
        )["error"]
            == "recovery_required",
    )?;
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
        s.tracks.push(Row {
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

fn authenticated_budget(fixture: bool) -> Option<Instant> {
    if crate::service_config::persistent() {
        None
    } else {
        Some(Instant::now() + Duration::from_secs(if fixture { 60 } else { 180 }))
    }
}

fn job_limit_reached(jobs: u32, persistent: bool) -> bool {
    !persistent && jobs >= MAX_JOBS
}
pub(crate) fn service_policy_fixture_checks() -> Result<u32> {
    let mut checks = 0;
    let mut check = |v: bool| -> Result<()> {
        if !v {
            return Err(Failure::new("service_policy_fixture", 9));
        }
        checks += 1;
        Ok(())
    };
    check(job_limit_reached(1000, false))?;
    check(!job_limit_reached(1001, true))?;
    check(!job_limit_reached(u32::MAX, true))?;
    let mut state = State::new("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(), u64::MAX);
    state.clear();
    check(state.generation_exhausted && state.generation == u64::MAX)?;
    state.refresh();
    check(state.error == Some("operation_limit"))?;
    check(u32::MAX.saturating_add(1) == u32::MAX)?;
    Ok(checks)
}

// Persistent service supervision is in the native binary, never a host restart policy.
async fn run_persistent(counts: Counters, fixture: Option<Arc<Mutex<epoch_recovery::Fixture>>>) -> Result<()> {
    crate::service_config::guard()?;
    // Hold the state-directory lock until native and managed helper both retire.
    let _runtime_owner = if fixture.is_none() {
        Some(crate::service_config::own_runtime()?)
    } else { None };
    let managed_audio = fixture.is_none()
        && crate::service_config::settings().is_some_and(|s| s.manage_audio_helper);
    let (stop, stopped)=watch::channel(false);
    let operation=supervise_epochs(counts,fixture,stopped);
    tokio::pin!(operation);
    let interrupt=tokio::signal::ctrl_c();tokio::pin!(interrupt);
    let mut terminate=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_|Failure::new("resident_service",13))?;
    let (audio_stop, audio_stopped)=watch::channel(false);
    // One direct child per persistent service, never per enrollment/retry epoch.
    // The task drains pipes while the existing epoch joins native playback.
    let audio = managed_audio.then(|| tokio::spawn(crate::managed_audio::run(audio_stopped)));
    let outcome=tokio::select! {biased;
        _=&mut interrupt=>None, _=terminate.recv()=>None,
        result=&mut operation=>Some(result),
    };
    let result=match outcome {
        Some(result)=>result,
        None=>{
            stop.send_replace(true);
            // Native STOP/close joins before the resident helper receives TERM.
            operation.await
        }
    };
    audio_stop.send_replace(true);
    let audio_result=match audio {
        Some(audio)=>match audio.await {
            Ok(Ok(()))=>Ok(()),
            _=>Err(Failure::new("managed_audio",13)),
        },
        None=>Ok(()),
    };
    // A missing/failed helper fences audio, not auth/catalog availability. Its
    // eventual shutdown result still cannot masquerade as a normal clean join.
    result?;
    audio_result
}
async fn supervise_epochs(counts: Counters, fixture: Option<Arc<Mutex<epoch_recovery::Fixture>>>, stopped: watch::Receiver<bool>) -> Result<()> {
    let mut held=None;let mut delay=Duration::ZERO;let mut ceiling=Duration::ZERO;let mut retry_floor=Duration::ZERO;let mut carried_logout=false;let mut observed=None;
    let diagnostic=Arc::new(Mutex::new((crate::RecoveryReason::Unknown,0)));
    let resume=Arc::new(Mutex::new(epoch_recovery::ResumeState::default()));
    loop {
        if *stopped.borrow(){return Ok(());}
        let (local_stop,local_stopped)=watch::channel(false);
        let mut context=epoch_recovery::Context::new(held.take(),delay,fixture.clone(),stopped.clone(),local_stop);
        context.resume=resume.clone();context.diagnostics=diagnostic.clone();
        context.min_delay=retry_floor;
        if let Some(observed)=observed {context.inherit(observed);}
        let context=Arc::new(context);
        if carried_logout {context.request_logout();}
        let outcome=run_epoch(counts.clone(),context.clone(),local_stopped).await?;
        if *stopped.borrow(){
            // A Logout admitted at the very end of a clean handoff still owns
            // its erase even when a signal prevents the receiving epoch.
            if context.logout() {
                if let Some(held)=context.take_held() {
                    drop(held.payload);
                    let erased=owned_fs(move||held.vault.remove()).await?;
                    if erased.uncertain || erased.value.is_err(){return Err(Failure::new("enrollment_vault",13));}
                    counts.lock().unwrap_or_else(|e|e.into_inner()).logout_completed=true;
                }
            }
            return Ok(());
        }
        // Only the clean handoff path can populate this payload; fatal results
        // never reach this point. Every new epoch receives a fresh Session.
        if matches!(outcome,EpochOutcome::Shutdown){return Ok(());}
        held=Some(context.take_held().ok_or_else(||Failure::new("session_recovery_handoff",13))?);
        carried_logout=context.logout();
        let previous=if context.authenticated() || context.expedited() {Duration::ZERO}else{ceiling};
        let (next,wait)=epoch_recovery::next_delay(previous);
        ceiling=next;
        delay=if fixture.is_some(){next}else{wait};
        retry_floor=context.retry_floor();
        delay=delay.max(retry_floor);
        observed=Some(context.observed());
    }
}
enum EpochOutcome {Shutdown,InvalidatedClean,SavedAuthTransient}
async fn run_epoch(counts: Counters, context: Arc<epoch_recovery::Context>, stopped: watch::Receiver<bool>) -> Result<EpochOutcome> {
    unsafe {libc::umask(0o077);}
    let mut random=[0u8;24];openssl::rand::rand_bytes(&mut random).map_err(|_|Failure::new("enrollment",13))?;
    let instance=random[..16].iter().map(|b|format!("{b:02x}")).collect();
    let epoch=(u64::from_be_bytes(random[16..].try_into().unwrap())&((1u64<<52)-1))|(1u64<<52);
    let state=Arc::new(Mutex::new(State::new(instance,epoch)));
    {
        let mut s=state.lock().unwrap_or_else(|e|e.into_inner());
        s.playback_enabled=true;s.recovery_context=Some(context.clone());
        s.paging_enabled=context.fixture.as_ref().map_or(true,|f|f.lock().unwrap_or_else(|e|e.into_inner()).paging);
        if context.continuation {epoch_recovery::recovering(&mut s);}
        if let Some(saved)=&context.resume.lock().unwrap_or_else(|e|e.into_inner()).saved {
            s.playback=saved.view;s.playback.sink_running=false;s.playback.control_pending=false;
            s.queue=saved.queue.clone();s.reconnecting=true;
        }
        if let Some(failed)=context.resume.lock().unwrap_or_else(|e|e.into_inner()).failed {s.playback=failed;}
    }
    #[cfg(test)]
    if let Some(f)=&context.fixture {f.lock().unwrap().epoch_states.push(state.clone());}
    let socket=SocketOwner::bind()?;
    let (sender,receiver)=mpsc::channel(1);let (control_sender,control_receiver)=mpsc::channel(1);
    let (cancel,control)=watch::channel(None);
    let work=worker_epoch(false,Scenario::Success,state.clone(),counts.clone(),receiver,control_receiver,stopped,control,Some(context.clone()),false);
    tokio::pin!(work);
    // The loopback helper waits for invalidation before replying to DATA.
    // Sample inside the 750 ms packet deadline for that synthetic session.
    let helper_fixture = context.fixture.as_ref().is_some_and(|f| {
        f.lock().unwrap_or_else(|e| e.into_inner()).helper_path.is_some()
    });
    let mut monitor=tokio::time::interval(Duration::from_secs(1));
    monitor.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut global=context.global_stop.clone();let mut stop_seen=false;
    let mut handlers=tokio::task::JoinSet::new();
    // Every recovery epoch rebinds the socket; the process-level ready line is printed once.
    static READY: std::sync::Once = std::sync::Once::new();
    if context.fixture.is_none() { READY.call_once(|| {
        librespot_core::disc_println!("{}",json!({"event":"resident_service_ready","persistent":true,"simulation_discard":crate::service_config::settings().is_some_and(|s|s.discard_audio),"socket_ready":true,"lifetime_bounded":false}));
    }); }
    let mut transport_failure=None;let mut accepting=true;
    let mut accept_after=Instant::now();
    let result=loop {
        tokio::select! {biased;
            _=global.wait_for(|v|*v),if !stop_seen=>{
                stop_seen=true;
                // Remove active marker before intentionally stopping native owners.
                state.lock().unwrap_or_else(|e|e.into_inner()).fence_shutdown();
                context.fixture_shutdown_fenced();
                context.local_stop.send_replace(true);
            },
            _=monitor.tick(),if !stop_seen=>{
                context.expire_resume(&mut state.lock().unwrap_or_else(|e|e.into_inner()));
                context.observe_network(&state);
                context.observe_invalid(&state);
                let reconnecting=state.lock().unwrap_or_else(|e|e.into_inner()).reconnecting;
                monitor.reset_after(if reconnecting || helper_fixture {Duration::from_millis(250)}else{Duration::from_secs(1)});
            },
            result=&mut work=>{
                state.lock().unwrap_or_else(|e|e.into_inner()).fence_shutdown();
                break result;
            },
            _=handlers.join_next(),if !handlers.is_empty()=>{},
            _=tokio::time::sleep_until(accept_after),if Instant::now()<accept_after=>{},
            accepted=async {
                tokio::select! {biased;
                    error=context.fixture_accept_error()=>Err(error),
                    accepted=socket.listener.accept()=>accepted,
                }
            },if accepting && Instant::now()>=accept_after=>{
                match accepted {
                    Ok((stream,_)) if handlers.len()<4 => {
                        let(s,j,p,c,n)=(state.clone(),sender.clone(),control_sender.clone(),cancel.clone(),counts.clone());
                        handlers.spawn(async move{handle(stream,s,j,p,c,n).await;});
                    }
                    Ok(_) => {},
                    Err(error) if transient_accept(&error)=>{
                        accept_diagnostic(&error);accept_after=Instant::now()+Duration::from_millis(100);
                    },
                    Err(_) => {
                        transport_failure=Some(Failure::new("enrollment",13));accepting=false;
                        context.request_stop();
                        state.lock().unwrap_or_else(|e|e.into_inner()).fence_shutdown();
                        context.fixture_shutdown_fenced();
                        context.local_stop.send_replace(true);
                    }
                }
            },
        }
    };
    drop(socket);drop(sender);handlers.abort_all();while handlers.join_next().await.is_some(){}
    if let Some(error)=transport_failure {return Err(error);}
    result?;
    if *context.global_stop.borrow(){return Ok(EpochOutcome::Shutdown);}
    if context.invalidating(){Ok(EpochOutcome::InvalidatedClean)}
    else if context.retry(){Ok(EpochOutcome::SavedAuthTransient)}
    else {Ok(EpochOutcome::Shutdown)}
}

#[cfg(test)]
mod duration_tests {
    use super::*;
    fn request() -> Value {
        json!({"v":7,"command":"track_durations","instance_id":"0123456789abcdef0123456789abcdef",
            "generation":7,"offset":5})
    }
    fn state() -> State {
        let mut state=State::new("0123456789abcdef0123456789abcdef".into(),12345);
        state.grant_present=true;state.busy=false;state.phase="ready";state.generation=7;state.offset=5;state.paging_qualified=true;
        state.tracks=vec![Row {art:Default::default(),uri:"private-uri".into(),title:"private-title".into(),artist:"private-artist".into(),duration_ms:Some(29_000)},
            Row {art:Default::default(),uri:"private-uri-2".into(),title:"private-title-2".into(),artist:"private-artist-2".into(),duration_ms:None}];
        state
    }
    fn reply(value: Value, state: &State) -> Value {
        track_durations_reply(&serde_json::from_value::<Request>(value).unwrap(), state)
    }
    #[test]
    fn numeric_reply_is_bound_readonly_and_legacy_rows_unchanged() {
        let state=state();
        let before=serde_json::to_value(&state).unwrap();
        assert_eq!(reply(request(),&state),json!({"v":7,"ok":true,"accepted":false,"error":null,
            "track_durations":{"schema_version":1,"generation":7,"offset":5,
                "rows":[{"index":0,"duration_ms":29000},{"index":1,"duration_ms":null}]}}));
        assert_eq!(serde_json::to_value(&state).unwrap(),before);
        assert_eq!(before["tracks"][0],json!({"uri":"private-uri","title":"private-title","artist":"private-artist"}));
        assert!(!reply(request(),&state).to_string().contains("private"));
        let state=Arc::new(Mutex::new(state));let counts=Arc::new(Mutex::new(Stats::default()));
        let (jobs,mut queued)=mpsc::channel(1);let (controls,mut controlled)=mpsc::channel(1);let (cancel,cancellation)=watch::channel(None);
        assert_eq!(dispatch(serde_json::from_value(request()).unwrap(),&state,&jobs,&controls,&cancel,&counts)["ok"],true);
        assert!(queued.try_recv().is_err() && controlled.try_recv().is_err() && cancellation.borrow().is_none());
    }
    #[test]
    fn stale_unavailable_and_invalid_requests_do_not_return_catalog() {
        let state=state();
        for (key,value) in [("instance_id",json!("1123456789abcdef0123456789abcdef")),("generation",json!(8)),("offset",json!(0)),
                            ("query",json!("private")),("index",json!(0)),("authorization_id",json!(1)),("v",json!(6))] {
            let mut value_request=request();value_request[key]=value;
            let result=reply(value_request,&state);assert_eq!(result["ok"],false);assert_eq!(result["track_durations"],Value::Null);
            assert!(!result.to_string().contains("private"));
        }
        for key in ["instance_id","generation","offset"] {let mut value=request();value.as_object_mut().unwrap().remove(key);assert_eq!(reply(value,&state)["ok"],false);}
        for key in ["generation","offset","query","unknown"] {let mut value=request();value[key]=Value::Null;assert!(serde_json::from_value::<Request>(value.clone()).is_err());
            assert_eq!(track_durations_parse_error(&serde_json::to_vec(&value).unwrap()),Some(json!({"v":7,"ok":false,"accepted":false,"error":"invalid_request","track_durations":null})));}
        let mut state=state;
        state.grant_present=false;assert_eq!(reply(request(),&state)["ok"],false);state.grant_present=true;
        state.busy=true;assert_eq!(reply(request(),&state)["ok"],false);state.busy=false;
        state.paging_qualified=false;assert_eq!(reply(request(),&state)["ok"],false);state.paging_qualified=true;
        state.phase="loading";assert_eq!(reply(request(),&state)["ok"],false);state.phase="ready";
        state.error=Some("private");assert_eq!(reply(request(),&state)["ok"],false);state.error=None;
        state.tracks.clear();assert_eq!(reply(request(),&state)["ok"],false);
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;
    fn request() -> Value {
        json!({"v":7,"command":"catalog_geometry","instance_id":"0123456789abcdef0123456789abcdef","generation":7,"offset":5})
    }
    fn state() -> State {
        let mut state=State::new("0123456789abcdef0123456789abcdef".into(),12345);
        state.grant_present=true;state.busy=false;state.phase="ready";state.generation=7;state.offset=5;state.paging_qualified=true;
        state.catalog_geometry=Some(catalog::paging::RootGeometry {eligible_inline_tracks:40,root_page_count:1,
            last_page_next_link:true,unresolved_page_hydration:false});
        state
    }
    fn reply(value: Value, state: &State) -> Value {
        catalog_geometry_reply(&serde_json::from_value::<Request>(value).unwrap(),state)
    }
    #[test]
    fn geometry_rpc_is_numeric_private_and_readonly() {
        let state=state();let before=serde_json::to_value(&state).unwrap();
        let value=reply(request(),&state);
        assert_eq!(value,json!({"v":7,"ok":true,"accepted":false,"error":null,"catalog_geometry":{
            "schema_version":1,"generation":7,"offset":5,"eligible_inline_tracks":40,"root_page_count":1,
            "last_page_next_link":true,"unresolved_page_hydration":false}}));
        assert_eq!(before,serde_json::to_value(&state).unwrap());assert!(before.get("catalog_geometry").is_none());
        assert!(!value.to_string().contains("0123456789abcdef"));
        let shared=Arc::new(Mutex::new(state));let counts=Arc::new(Mutex::new(Stats::default()));
        let (jobs,mut queued)=mpsc::channel(1);let (controls,mut controlled)=mpsc::channel(1);let (cancel,cancellation)=watch::channel(None);
        assert_eq!(dispatch(serde_json::from_value(request()).unwrap(),&shared,&jobs,&controls,&cancel,&counts)["ok"],true);
        assert!(queued.try_recv().is_err() && controlled.try_recv().is_err() && cancellation.borrow().is_none());
    }
    #[test]
    fn geometry_rpc_refuses_stale_invalid_reset_and_shutdown() {
        let ready=state();
        for (key,value) in [("instance_id",json!("1123456789abcdef0123456789abcdef")),("generation",json!(8)),("offset",json!(0)),
            ("query",json!("private")),("index",json!(0)),("authorization_id",json!(1)),("v",json!(6))] {
            let mut changed=request();changed[key]=value;let result=reply(changed,&ready);
            assert_eq!(result["ok"],false);assert_eq!(result["catalog_geometry"],Value::Null);
        }
        for key in ["instance_id","generation","offset"] {
            let mut changed=request();changed.as_object_mut().unwrap().remove(key);assert_eq!(reply(changed,&ready)["ok"],false);
        }
        for key in ["offset","unknown"] {
            let mut changed=request();changed[key]=Value::Null;let bytes=serde_json::to_vec(&changed).unwrap();
            assert!(serde_json::from_slice::<Request>(&bytes).is_err());
            assert_eq!(catalog_geometry_parse_error(&bytes).unwrap()["error"],"invalid_request");
        }
        for modify in [State::clear as fn(&mut State),State::fence_shutdown] {
            let mut state=state();modify(&mut state);assert!(state.catalog_geometry.is_none());
            assert_eq!(reply(request(),&state)["ok"],false);
        }
        let mut unavailable=state();unavailable.busy=true;assert_eq!(reply(request(),&unavailable)["ok"],false);
        unavailable.busy=false;unavailable.grant_present=false;assert_eq!(reply(request(),&unavailable)["ok"],false);
        unavailable.grant_present=true;unavailable.paging_qualified=false;assert_eq!(reply(request(),&unavailable)["ok"],false);
    }
}

#[cfg(test)]
mod library_probe_request_tests {
    use super::*;
    #[test]
    fn library_probe_requires_explicit_instance_and_catalog_generation() {
        let valid = r#"{"v":7,"command":"library_probe","instance_id":"0123456789abcdef0123456789abcdef","generation":0}"#;
        assert!(serde_json::from_str::<Request>(valid).unwrap().validate().is_ok());
        for invalid in [
            r#"{"v":7,"command":"library_probe"}"#,
            r#"{"v":7,"command":"library_probe","generation":0}"#,
            r#"{"v":7,"command":"library_probe","instance_id":"0123456789abcdef0123456789abcdef"}"#,
            r#"{"v":7,"command":"library_probe","instance_id":"0123456789abcdef0123456789abcdef","generation":0,"offset":0}"#,
            r#"{"v":7,"command":"library_probe","instance_id":"0123456789abcdef0123456789abcdef","generation":0,"query":"x"}"#,
        ] { assert!(serde_json::from_str::<Request>(invalid).unwrap().validate().is_err()); }
    }
}

#[cfg(test)]
#[path = "library_browser_fixtures.rs"]
mod library_browser_fixtures;

#[cfg(test)]
#[path = "artwork_fixtures.rs"]
mod artwork_fixtures;

#[cfg(test)]
#[path="audio_containment_fixtures.rs"]
mod audio_containment;

#[cfg(test)]
#[path="v8_fixtures.rs"]
mod v8_fixtures;

// Called by the offline HTTP harness with a browser produced by the real scan.
#[cfg(all(test, feature="offline-native-catalog-test"))]
pub(crate) fn assert_filter_queue_seed(browser:&catalog::library_browser::Browser,index:u8) {
    let mut state=State::new("a".repeat(32),1);
    state.queue.enabled=true;state.busy=false;
    state.playback.generation=7;
    state.tracks=browser.tracks().into_iter().map(Row::from).collect();
    assert!(queue_actor::seed(&mut state,index,Some(browser),None).is_ok());
    let request:Request=serde_json::from_value(json!({"v":8,"command":"queue_status"})).unwrap();
    let reply=queue_actor::reply(&request,&state);
    assert_eq!(reply["queue"]["kind"],"liked");
    assert_eq!(reply["queue"]["can_previous"],true);
    assert_eq!(queue_actor::resume_uri(&state.queue),Some(state.tracks[index as usize].uri.as_str()));
}

#[cfg(test)]
mod performance_tests {
    use super::*;
    #[tokio::test]
    async fn bounded_buffered_request_framing() {
        for (length,valid) in [(0,true),(511,true),(512,false)] {
            let (mut a,mut b)=UnixStream::pair().unwrap();
            let writer=async {a.write_all(&vec![b' ';length]).await.unwrap();a.write_all(b"\ntrailing").await.unwrap();};
            let (_,line)=tokio::join!(writer,request_line(&mut b));
            assert_eq!(line.is_ok(),valid);
            if valid {assert_eq!(line.unwrap().len(),length);}
        }
        let (a,mut b)=UnixStream::pair().unwrap();drop(a);
        assert_eq!(request_line(&mut b).await.unwrap_err().kind(),std::io::ErrorKind::UnexpectedEof);
    }
    #[test]
    fn single_parse_rejects_duplicate_fields_and_keeps_art_refusals() {
        assert!(matches!(parse_incoming(br#"{"v":8,"command":"status"}"#).unwrap(),Incoming::Request(_)));
        assert!(matches!(parse_incoming(br#"{"v":8,"v":7,"command":"status"}"#).unwrap(),Incoming::Invalid(_)));
        assert!(matches!(parse_incoming(br#"{"v":8,"command":"status","query":null}"#).unwrap(),Incoming::Invalid(_)));
    }
    #[test]
    fn status_snapshot_preserves_wire_values() {
        let shared=Arc::new(Mutex::new(State::new("0123456789abcdef0123456789abcdef".into(),7)));
        let counts=Arc::new(Mutex::new(Stats::default()));
        for (version,reconnecting) in [(7,false),(7,true),(8,false),(8,true)] {
            {let mut s=shared.lock().unwrap();s.reconnecting=reconnecting;s.tracks.push(Row{art:Default::default(),uri:"synthetic".into(),title:"Title".into(),artist:"Artist".into(),duration_ms:Some(1)});}
            let request=serde_json::from_value(json!({"v":version,"command":"status"})).unwrap();
            // JSON object member order has no wire meaning; the shipped UI
            // parses fields by name. Direct serialization uses declaration order,
            // while the former Value intermediate sorted keys alphabetically.
            let snapshot=serde_json::to_value(status_reply(request,&shared,&counts)).unwrap();
            let mut original=reply(&mut shared.lock().unwrap(),Ok(false));
            original["v"]=version.into();
            assert_eq!(serde_json::to_vec(&snapshot).unwrap(),serde_json::to_vec(&original).unwrap());
        }
    }
    #[test]
    fn auth_reason_is_v8_status_only_and_explicit() {
        for value in [json!(0),json!(2),json!(null),json!(true),json!("1"),json!(1.0)] {
            let request=serde_json::from_value::<Request>(json!({"v":8,"command":"status","auth_reason":value}));
            assert!(request.is_err() || request.unwrap().validate().is_err());
        }
        for (v,command) in [(7,"status"),(8,"info"),(8,"completion"),(8,"logout"),(8,"authorize")] {
            assert!(serde_json::from_value::<Request>(json!({"v":v,"command":command,"auth_reason":1})).unwrap().validate().is_err());
        }
        assert!(matches!(parse_incoming(br#"{"v":8,"command":"status","auth_reason":1,"auth_reason":1}"#).unwrap(),Incoming::Invalid(_)));
    }
    #[test]
    fn signed_out_status_matches_shared_ui_fixtures() {
        let shared=Arc::new(Mutex::new(State::new("a".repeat(32),7)));
        let counts=Arc::new(Mutex::new(Stats::default()));
        for (reason,plain,opt_in) in [
            ("credentials_refused",include_str!("../tests/fixtures/refused-status-default.json"),include_str!("../tests/fixtures/refused-status-opt-in.json")),
            ("logout_failed",include_str!("../tests/fixtures/logout-failed-status-default.json"),include_str!("../tests/fixtures/logout-failed-status-opt-in.json")),
        ] {
            {let mut s=shared.lock().unwrap();s.auth_phase("error",false);s.phase="signed_out";s.error=Some(reason);}
            for (opt,fixture) in [(false,plain),(true,opt_in)] {
                let mut request=json!({"v":8,"command":"status"});if opt {request["auth_reason"]=json!(1);}
                let wire=serde_json::to_value(status_reply(serde_json::from_value(request).unwrap(),&shared,&counts)).unwrap();
                assert_eq!(wire,serde_json::from_str::<Value>(fixture).unwrap());
            }
            let mutation=reply(&mut shared.lock().unwrap(),Ok(false));assert!(mutation["state"]["error"].is_null());
            let request=serde_json::from_value(json!({"v":7,"command":"status"})).unwrap();
            assert!(status_reply(request,&shared,&counts).state.error.is_none());
        }
        for reason in ["premium_required","client_banned","authentication_failed"] {
            {let mut s=shared.lock().unwrap();s.error=Some(reason);s.authorization.id=5;}
            for opt in [false,true] {
                let mut request=json!({"v":8,"command":"status"});if opt {request["auth_reason"]=json!(1);}
                let wire=status_reply(serde_json::from_value(request).unwrap(),&shared,&counts);
                assert_eq!(wire.state.error,if opt{Some(reason)}else{None});
                assert_eq!(wire.state.authorization.phase,"error");
            }
        }
    }
    #[test]
    #[ignore = "host microbenchmark; run with --ignored --nocapture"]
    fn status_poll_cost() {
        use std::hint::black_box;
        let shared=Arc::new(Mutex::new(State::new("0123456789abcdef0123456789abcdef".into(),7)));
        let counts=Arc::new(Mutex::new(Stats::default()));
        {let mut state=shared.lock().unwrap();for _ in 0..10 {state.tracks.push(Row{art:Default::default(),uri:"spotify:track:synthetic".into(),title:"Synthetic title".into(),artist:"Synthetic artist".into(),duration_ms:Some(1000)});}}
        let bytes=br#"{"v":8,"command":"status"}"#;
        for direct in [false,true] {
            let started=std::time::Instant::now();
            for _ in 0..5000 {
                let request=match if direct {parse_incoming(black_box(bytes))}else{serde_json::from_slice::<Incoming>(black_box(bytes))}.unwrap() {Incoming::Request(r)=>r,_=>panic!("request")};
                let response=status_reply(request,&shared,&counts);
                let encoded=if direct {serde_json::to_vec(&response).unwrap()}else{serde_json::to_vec(&serde_json::to_value(response).unwrap()).unwrap()};
                black_box(encoded);
            }
            librespot_core::disc_eprintln!("status_poll direct={direct} iterations=5000 elapsed_us={}",started.elapsed().as_micros());
        }
    }

}

#[cfg(test)]
mod spin_tests {
    use super::*;
    #[tokio::test(flavor="current_thread")]
    async fn closed_playback_watch_waits_for_fallback_instead_of_spinning() {
        let (sender, receiver)=watch::channel(());
        drop(sender);
        let mut changed=Some(receiver);
        assert!(tokio::time::timeout(Duration::from_millis(20),playback_change(&mut changed)).await.is_err());
        assert!(changed.is_none());
    }
    #[tokio::test(flavor="current_thread")]
    async fn failed_terminal_refresh_does_not_wake_its_own_queue_loop() {
        let session=librespot_core::Session::new(librespot_core::config::SessionConfig::default(),None);
        let mut player=ResidentPlayer::new(session.clone());
        let loaded=player.enqueue_completion_fixture(vec![
            librespot_playback::player::FixtureDecoderStep::Samples(vec![0.25;882]),
            librespot_playback::player::FixtureDecoderStep::Exhausted,
        ]).ok().unwrap();
        loaded.await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(2),async {
            while !player.handle().completion_snapshot().ok().unwrap().terminal_observed {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }).await.unwrap();
        // Uncertified terminal exhaustion is a failure, as a restore used to be.
        assert!(player.handle().snapshot().ok().unwrap().failed);
        let mut state=State::new("a".repeat(32),20);
        state.playback_handle=Some(player.handle());state.queue.enabled=true;
        let shared=Arc::new(Mutex::new(state));
        shared.lock().unwrap().refresh(); // Publish the first failure interruption.
        let mut changed=Some(player.handle().subscribe());
        for inside_catalog in [false,true] {
            for _ in 0..16 {assert!(queue_actor::natural(&shared,inside_catalog).is_none());}
            assert!(!changed.as_ref().unwrap().has_changed().unwrap());
        }
        // A sibling IPC/timer task on the main runtime must still be polled.
        assert!(tokio::time::timeout(Duration::from_millis(20),playback_change(&mut changed)).await.is_err());
        player.close().await.ok().unwrap();session.shutdown();
    }
}

#[cfg(test)]
#[path="resilience_actor_tests.rs"]
mod resilience_actor_tests;

#[cfg(test)]
#[path="diagnostic_tests.rs"]
mod diagnostic_tests;

#[cfg(test)]
mod invariant_tests {
    use super::*;
    #[test]
    fn stale_and_missing_catalog_results_are_contained_without_losing_authentication() {
        let mut state=State::new("a".repeat(32),1);state.generation=7;state.grant_present=true;
        state.busy=true;state.work=WorkKind::Catalog;state.phase="searching";
        let library=Job::Library(LibraryJob {action:catalog::library_browser::Action::Playlists,
            instance:state.instance.clone(),generation:6});
        assert!(contain_publication_invariant(&mut state,&library,true,false));
        assert_eq!(state.phase,"searching");assert!(state.busy && state.grant_present);
        let library=Job::Library(LibraryJob {action:catalog::library_browser::Action::Playlists,
            instance:state.instance.clone(),generation:7});
        assert!(contain_publication_invariant(&mut state,&library,false,false));
        assert_eq!(state.error,Some("library_unavailable"));assert!(!state.busy && state.grant_present);
        state.paging_root=Some(catalog::paging::Root::Collection);
        let page=Job::Page(CatalogJob {root:catalog::paging::Root::Collection,offset:20,
            previous_generation:Some(6),generation:7,instance:state.instance.clone()});
        assert!(contain_publication_invariant(&mut state,&page,false,false));
        assert_eq!(state.error,Some("operation_failed"));assert!(state.grant_present);
        assert!(!contain_publication_invariant(&mut state,&page,false,true));
        state.paging_root=None;
        assert!(contain_publication_invariant(&mut state,&page,false,true));
    }
}
