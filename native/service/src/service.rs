//! Private bounded resident simulation. Queue acceptance never means audible output.
use crate::{
    Cancellation, Failure, Flags, OwnedSession, Result, catalog, host_only, persistence, playback,
    vault::{Payload, Vault},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Semaphore, mpsc, watch},
};

const CLIENT: &str = "65b708073fc0480ea92a077233ca87bd";
const MAX_JOBS: u32 = 1000;
type Shared = Arc<Mutex<State>>;
#[derive(Clone, Serialize)]
struct Row {
    uri: String,
    title: String,
    artist: String,
}
impl From<catalog::CatalogRow> for Row {
    fn from(row: catalog::CatalogRow) -> Self {
        Self {
            uri: row.uri,
            title: row.title,
            artist: row.artist,
        }
    }
}
#[derive(Serialize)]
struct Authorization {
    id: u64,
    phase: &'static str,
    phone_url: &'static str,
    remaining_ms: u64,
    cancelable: bool,
    step: &'static str,
}
#[derive(Serialize)]
struct State {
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
    #[serde(skip)]
    jobs: u32,
}
impl State {
    fn new(generation: u64) -> Self {
        Self {
            grant_present: false,
            authorization: Authorization {
                id: 0,
                phase: "idle",
                phone_url: "",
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
            jobs: 0,
        }
    }
    fn clear(&mut self) {
        self.tracks.clear();
        self.query.clear();
        self.has_more = false;
        self.load_queued = false;
        self.generation += 1;
    }
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Command {
    Status,
    Info,
    Search,
    SavedTracks,
    Select,
    Logout,
    Authorize,
    CancelAuthorization,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    v: u8,
    command: Command,
    query: Option<String>,
    offset: Option<u32>,
    index: Option<u8>,
    generation: Option<u64>,
}
impl Request {
    fn validate(&self) -> std::result::Result<(), &'static str> {
        if self.v != 4 {
            return Err("unsupported_version");
        }
        let plain = self.query.is_none()
            && self.offset.is_none()
            && self.index.is_none()
            && self.generation.is_none();
        match self.command {
            Command::Status | Command::Info | Command::Logout | Command::Authorize if plain => {
                Ok(())
            }
            Command::CancelAuthorization
                if self.query.is_none() && self.offset.is_none() && self.index.is_none() =>
            {
                Ok(())
            }
            Command::Search
                if self.query.as_deref().is_some_and(|q| {
                    !q.trim().is_empty() && q.len() <= 96 && !q.chars().any(char::is_control)
                }) && self.index.is_none()
                    && self.generation.is_none() =>
            {
                if self.offset.unwrap_or(0) != 0 {
                    Err("pagination_unqualified")
                } else {
                    Ok(())
                }
            }
            Command::SavedTracks
                if self.query.is_none() && self.index.is_none() && self.generation.is_none() =>
            {
                if self.offset.unwrap_or(0) != 0 {
                    Err("pagination_unqualified")
                } else {
                    Ok(())
                }
            }
            Command::Select
                if self.query.is_none()
                    && self.offset.is_none()
                    && self.index.is_some_and(|i| i < 5)
                    && self.generation.is_some() =>
            {
                Ok(())
            }
            _ => Err("invalid_parameters"),
        }
    }
}
enum Job {
    Search(String),
    Collection,
    Select(String, u8),
    Logout,
}
#[derive(Default)]
struct Stats {
    checks: u32,
    authenticated: bool,
    vault_loaded: bool,
    vault_commit_durable: bool,
    logout_completed: bool,
    searches_completed: u32,
    collections_completed: u32,
    selections_completed: u32,
    selected_index: Option<u8>,
    pcm: playback::State,
    qualification_failed: bool,
}
type Counters = Arc<Mutex<Stats>>;

fn reply(state: &State, result: std::result::Result<bool, &'static str>) -> Value {
    json!({"v":4,"ok":result.is_ok(),"accepted":result.as_ref().is_ok_and(|accepted|*accepted),"error":result.err(),"state":state})
}
fn dispatch(
    request: Request,
    state: &Shared,
    jobs: &mpsc::Sender<Job>,
    counters: &Counters,
) -> Value {
    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
    let valid = request.validate();
    if request.command == Command::Info {
        return json!({"v":4,"ok":valid.is_ok(),"accepted":false,"error":valid.err(),"info":if valid.is_ok(){json!({"client_id":CLIENT,"pairing_url":"https://accounts.spotify.com/pair","backend":"native"})}else{Value::Null}});
    }
    let result = (|| {
        valid?;
        if request.command == Command::Status {
            return Ok(false);
        }
        if matches!(
            request.command,
            Command::Authorize | Command::CancelAuthorization
        ) {
            return Err("authorization_unqualified");
        }
        if state.busy {
            return Err("busy");
        }
        if state.jobs >= MAX_JOBS {
            return Err("operation_limit");
        }
        if !state.grant_present && request.command != Command::Logout {
            return Err("setup_required");
        }
        let job = match request.command {
            Command::Search => Job::Search(request.query.unwrap()),
            Command::SavedTracks => Job::Collection,
            Command::Select => {
                if request.generation != Some(state.generation) || state.error.is_some() {
                    return Err("stale_selection");
                }
                let index = request.index.unwrap();
                let row = state.tracks.get(index as usize).ok_or("stale_selection")?;
                Job::Select(row.uri.clone(), index)
            }
            Command::Logout => Job::Logout,
            _ => return Err("invalid_parameters"),
        };
        jobs.try_send(job).map_err(|_| "busy")?;
        state.jobs += 1;
        state.busy = true;
        state.error = None;
        match request.command {
            Command::Search => {
                state.clear();
                state.phase = "searching";
            }
            Command::SavedTracks => {
                state.clear();
                state.phase = "library_loading";
            }
            Command::Select => {
                state.load_queued = true;
                state.phase = "load_queued";
            }
            _ => {
                state.clear();
                state.phase = "signing_out";
            }
        }
        Ok(true)
    })();
    let mut counts = counters.lock().unwrap_or_else(|e| e.into_inner());
    counts.checks = (counts.checks + 1).min(MAX_JOBS);
    reply(&state, result)
}

pub(super) fn peer(stream: &UnixStream) -> bool {
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        ) == 0
            && length as usize == std::mem::size_of::<libc::ucred>()
            && credentials.uid == libc::geteuid()
    }
}
async fn handle(mut stream: UnixStream, state: Shared, jobs: mpsc::Sender<Job>, counts: Counters) {
    if !peer(&stream) {
        return;
    }
    let exchange = async {
        let mut bytes = Vec::new();
        loop {
            let mut byte = [0];
            if stream.read(&mut byte).await.ok() != Some(1) {
                return;
            }
            if byte[0] == b'\n' {
                break;
            }
            if bytes.len() >= 511 {
                return;
            }
            bytes.push(byte[0]);
        }
        let response = match serde_json::from_slice::<Request>(&bytes) {
            Ok(request) => dispatch(request, &state, &jobs, &counts),
            Err(_) => reply(
                &state.lock().unwrap_or_else(|e| e.into_inner()),
                Err("invalid_request"),
            ),
        };
        let Ok(mut encoded) = serde_json::to_vec(&response) else {
            return;
        };
        if encoded.len() > 8191 {
            return;
        }
        encoded.push(b'\n');
        let _ = stream.write_all(&encoded).await;
    };
    let _ = tokio::time::timeout(Duration::from_millis(750), exchange).await;
}

pub(super) struct SocketOwner {
    pub(super) listener: UnixListener,
    dev: u64,
    ino: u64,
    path: std::path::PathBuf,
}
impl SocketOwner {
    pub(super) fn bind() -> Result<Self> {
        let path = crate::service_config::catalog_socket().to_path_buf();
        let directory =
            fs::symlink_metadata(path.parent().ok_or_else(|| Failure::new("resident", 3))?)
                .map_err(|_| Failure::new("resident", 13))?;
        if !directory.file_type().is_dir()
            || directory.uid() != unsafe { libc::geteuid() }
            || directory.mode() & 0o7777 != 0o700
        {
            return Err(Failure::new("resident", 7));
        }
        let listener = UnixListener::bind(&path).map_err(|_| Failure::new("resident", 13))?;
        let metadata = fs::symlink_metadata(&path).map_err(|_| Failure::new("resident", 13))?;
        let owner = Self {
            listener,
            dev: metadata.dev(),
            ino: metadata.ino(),
            path,
        };
        fs::set_permissions(&owner.path, fs::Permissions::from_mode(0o600))
            .map_err(|_| Failure::new("resident", 13))?;
        Ok(owner)
    }
}
impl Drop for SocketOwner {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.path) {
            if metadata.dev() == self.dev && metadata.ino() == self.ino {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

enum Owner {
    Native(OwnedSession, Vault, Payload),
    Fixture(Vault, Payload),
}
impl Owner {
    fn erase(self) -> Vault {
        match self {
            Self::Native(session, vault, payload) => {
                drop(session);
                drop(payload);
                vault
            }
            Self::Fixture(vault, payload) => {
                drop(payload);
                vault
            }
        }
    }
}
fn fixture_rows(query: bool) -> Vec<Row> {
    (0..5)
        .map(|index| Row {
            uri: format!(
                "spotify:track:{}",
                librespot_core::SpotifyId {
                    id: if query { index + 1 } else { index + 11 }
                }
                .to_base62()
                .unwrap_or_default()
            ),
            title: format!("Synthetic track {index}"),
            artist: "Synthetic artist".into(),
        })
        .collect()
}
fn record_selection(stats: &mut Stats, index: u8, result: &Result<()>, pcm: playback::State) {
    if result.is_ok() {
        stats.selected_index = Some(index);
        stats.pcm = pcm;
        stats.selections_completed += 1;
    } else {
        stats.qualification_failed = true;
    }
}
async fn worker(
    fixture: bool,
    state: Shared,
    counts: Counters,
    mut jobs: mpsc::Receiver<Job>,
    mut cancellation: Cancellation,
    stopping: watch::Receiver<bool>,
) -> Result<()> {
    let restored = if fixture {
        persistence::resident_fixture_restore(&mut cancellation)
            .await
            .map(|(v, p)| Owner::Fixture(v, p))
    } else {
        persistence::resident_restore(&mut cancellation, &mut Flags::default())
            .await
            .map(|(s, v, p)| Owner::Native(s, v, p))
    };
    if *stopping.borrow() {
        return Ok(());
    }
    let mut owner = match restored {
        Ok(owner) => {
            {
                let mut stats = counts.lock().unwrap_or_else(|e| e.into_inner());
                stats.vault_loaded = true;
                stats.authenticated = !fixture;
                stats.vault_commit_durable = !fixture;
            }
            if !fixture {
                playback::prepare_scratch()?;
            }
            let mut status = state.lock().unwrap_or_else(|e| e.into_inner());
            status.busy = false;
            status.grant_present = true;
            status.authorization.phase = "complete";
            status.phase = "signed_in";
            Some(owner)
        }
        Err(_) => {
            let mut status = state.lock().unwrap_or_else(|e| e.into_inner());
            status.clear();
            status.busy = false;
            status.phase = "error";
            status.error = Some("restore_failed");
            None
        }
    };
    loop {
        let job = tokio::select! {biased;_ = cancellation.as_mut()=>break,job=jobs.recv()=>match job{Some(job)=>job,None=>break}};
        let result: Result<Option<Vec<Row>>> = match job {
            Job::Logout => {
                async {
                    if fixture {
                        crate::bounded(
                            "vault",
                            1,
                            async {
                                tokio::time::sleep(Duration::from_millis(250)).await;
                                Ok(())
                            },
                            &mut cancellation,
                        )
                        .await?;
                    }
                    if let Some(existing) = owner.take() {
                        persistence::resident_erase(existing.erase(), &mut cancellation).await?;
                    } else if !counts
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .logout_completed
                    {
                        return Err(Failure::new("vault", 13));
                    }
                    Ok(None)
                }
                .await
            }
            Job::Search(ref query) => {
                if fixture {
                    crate::bounded(
                        "catalog_search",
                        1,
                        async {
                            tokio::time::sleep(Duration::from_millis(250)).await;
                            Ok(Some(fixture_rows(true)))
                        },
                        &mut cancellation,
                    )
                    .await
                } else if let Some(Owner::Native(session, _, _)) = &owner {
                    catalog::search(&session.0, query, &mut cancellation)
                        .await
                        .map(|rows| Some(rows.into_iter().map(Row::from).collect()))
                } else {
                    Err(Failure::new("resident", 9))
                }
            }
            Job::Collection => {
                if fixture {
                    crate::bounded(
                        "catalog_collection",
                        1,
                        async {
                            tokio::time::sleep(Duration::from_millis(250)).await;
                            Ok(Some(fixture_rows(false)))
                        },
                        &mut cancellation,
                    )
                    .await
                } else if let Some(Owner::Native(session, _, _)) = &owner {
                    catalog::collection(&session.0, &mut cancellation)
                        .await
                        .map(|rows| Some(rows.into_iter().map(Row::from).collect()))
                } else {
                    Err(Failure::new("resident", 9))
                }
            }
            Job::Select(ref uri, index) => {
                let pcm = Arc::new(Mutex::new(playback::State::default()));
                let result = if fixture {
                    crate::bounded(
                        "playback",
                        1,
                        async {
                            tokio::time::sleep(Duration::from_millis(250)).await;
                            if catalog::valid_track(uri) {
                                Ok(())
                            } else {
                                Err(Failure::new("playback", 9))
                            }
                        },
                        &mut cancellation,
                    )
                    .await
                } else if let Some(Owner::Native(session, _, _)) = &owner {
                    playback::probe_resident(&session.0, uri, &pcm, &mut cancellation).await
                } else {
                    Err(Failure::new("resident", 9))
                };
                let mut stats = counts.lock().unwrap_or_else(|e| e.into_inner());
                if !*stopping.borrow() {
                    record_selection(&mut stats, index, &result, playback::snapshot(&pcm));
                }
                result.map(|_| None)
            }
        };
        if *stopping.borrow() {
            break;
        }
        let mut status = state.lock().unwrap_or_else(|e| e.into_inner());
        status.busy = false;
        status.load_queued = false;
        match result {
            Ok(rows) => {
                if let Some(rows) = rows {
                    status.tracks = rows;
                    status.phase = "ready";
                }
                match job {
                    Job::Search(query) => {
                        status.query = query;
                        counts
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .searches_completed += 1;
                    }
                    Job::Collection => {
                        counts
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .collections_completed += 1;
                    }
                    Job::Select(_, _) => {
                        status.phase = "playback_complete";
                    }
                    Job::Logout => {
                        status.grant_present = false;
                        status.authorization.phase = "idle";
                        status.phase = "signed_out";
                        counts
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .logout_completed = true;
                    }
                }
            }
            Err(error) => {
                counts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .qualification_failed = true;
                status.clear();
                status.phase = "error";
                status.error = Some("operation_failed");
                if matches!(job, Job::Logout) {
                    status.grant_present = false;
                    status.authorization.phase = "idle";
                }
                if error.phase == "playback_cleanup" {
                    drop(owner.take());
                    status.grant_present = false;
                    status.authorization.phase = "idle";
                    return Err(error);
                }
            }
        }
        if *stopping.borrow() {
            break;
        }
    }
    drop(owner);
    Ok(())
}

fn summary(fixture: bool, result: &Result<()>, stats: &Counters) -> Value {
    let stats = stats.lock().unwrap_or_else(|e| e.into_inner());
    let pcm = stats.pcm.pcm_qualified();
    let success = result.is_ok()
        && !stats.qualification_failed
        && stats.checks > 0
        && stats.vault_loaded
        && (fixture
            || (stats.authenticated
                && stats.vault_commit_durable
                && stats.selections_completed > 0
                && pcm));
    json!({"event":"qualification_resident_summary","success":success,"fixture_only":fixture,
        "checks":stats.checks,"authenticated":stats.authenticated,"vault_loaded":stats.vault_loaded,
        "vault_commit_durable":stats.vault_commit_durable,"logout_completed":stats.logout_completed,
        "searches_completed":stats.searches_completed,"collections_completed":stats.collections_completed,
        "selections_completed":stats.selections_completed,"selected_index":stats.selected_index.map_or(5,|i|i),
        "pcm_qualified":pcm,"pcm_samples":stats.pcm.pcm_samples,"pcm_bytes":stats.pcm.pcm_samples*2,
        "pcm_nonzero_samples":stats.pcm.pcm_nonzero_samples,"synthetic_pcm":false,
        "account_content_exposed":false,"paging_qualified":false,"pcm_files":false,
        "speaker_output":false,"hardware_actions":0})
}

pub(super) async fn run(fixture: bool) -> Result<()> {
    let counts = Arc::new(Mutex::new(Stats::default()));
    let result = run_inner(fixture, counts.clone()).await;
    librespot_core::disc_println!("{}", summary(fixture, &result, &counts));
    result
}
async fn run_inner(fixture: bool, counts: Counters) -> Result<()> {
    host_only(fixture)?;
    unsafe {
        libc::umask(0o077);
    }
    if fixture {
        counts.lock().unwrap_or_else(|e| e.into_inner()).checks = fixture_checks()?;
    }
    let mut random = [0; 8];
    openssl::rand::rand_bytes(&mut random).map_err(|_| Failure::new("resident", 13))?;
    let epoch = (u64::from_be_bytes(random) & ((1u64 << 52) - 1)) | (1u64 << 52);
    let state = Arc::new(Mutex::new(State::new(epoch)));
    let socket = SocketOwner::bind()?;
    let (sender, receiver) = mpsc::channel(1);
    let (stop, mut stopped) = watch::channel(false);
    let stopping = stopped.clone();
    let cancellation: Cancellation = Box::pin(async move {
        let _ = stopped.wait_for(|value| *value).await;
        Ok(())
    });
    let work = worker(
        fixture,
        state.clone(),
        counts.clone(),
        receiver,
        cancellation,
        stopping,
    );
    tokio::pin!(work);
    let permits = Arc::new(Semaphore::new(4));
    let mut handlers = tokio::task::JoinSet::new();
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    let lifetime = tokio::time::sleep(Duration::from_secs(173));
    tokio::pin!(lifetime);
    librespot_core::disc_println!(
        "{}",
        json!({"event":"qualification_resident_ready","fixture_only":fixture,"socket_ready":true,"lifetime_seconds":180,"hardware_actions":0})
    );
    let (result, ended) = loop {
        tokio::select! {biased;
            _=&mut interrupt=>break (None,false),
            _=&mut lifetime=>break (None,false),
            result=&mut work=>break (Some(result),true),
            _=handlers.join_next(),if !handlers.is_empty()=>{},
            accepted=socket.listener.accept()=>{
                let (stream,_)=match accepted {Ok(value)=>value,Err(_)=>break (Some(Err(Failure::new("resident",13))),false)};
                if handlers.len()<4{if let Ok(permit)=permits.clone().try_acquire_owned(){let s=state.clone();let j=sender.clone();let c=counts.clone();handlers.spawn(async move{let _permit=permit;handle(stream,s,j,c).await;});}}
            },
        }
    };
    drop(sender);
    let _ = stop.send(true);
    drop(socket);
    handlers.abort_all();
    while handlers.join_next().await.is_some() {}
    if !ended {
        tokio::time::timeout(Duration::from_secs(6), &mut work)
            .await
            .map_err(|_| Failure::new("resident", 4))??;
    }
    result.unwrap_or(Ok(()))
}

fn fixture_checks() -> Result<u32> {
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<()> {
        if !passed {
            return Err(Failure::new("resident_fixture", 13));
        }
        checks += 1;
        Ok(())
    };
    let ready = |generation: u64| {
        let mut state = State::new(generation);
        state.busy = false;
        state.grant_present = true;
        state.phase = "ready";
        state.tracks = fixture_rows(true);
        Arc::new(Mutex::new(state))
    };
    let state = ready(12345);
    let stats = Arc::new(Mutex::new(Stats::default()));
    let (sender, mut receiver) = mpsc::channel(1);
    let request = |value: Value| {
        serde_json::from_value::<Request>(value).map_err(|_| Failure::new("resident_fixture", 13))
    };
    check(
        dispatch(
            request(json!({"v":4,"command":"search","query":"x","offset":1}))?,
            &state,
            &sender,
            &stats,
        )["error"]
            == "pagination_unqualified",
    )?;
    check(
        dispatch(
            request(json!({"v":4,"command":"select","generation":12344,"index":0}))?,
            &state,
            &sender,
            &stats,
        )["error"]
            == "stale_selection",
    )?;
    check(
        dispatch(
            request(json!({"v":4,"command":"select","generation":12345,"index":3}))?,
            &state,
            &sender,
            &stats,
        )["accepted"]
            == true,
    )?;
    match receiver.try_recv() {
        Ok(Job::Select(uri, index)) => check(index == 3 && uri == fixture_rows(true)[3].uri)?,
        _ => return Err(Failure::new("resident_fixture", 13)),
    };
    check(
        dispatch(
            request(json!({"v":4,"command":"status"}))?,
            &state,
            &sender,
            &stats,
        )["state"]["phase"]
            == "load_queued",
    )?;
    check(
        dispatch(
            request(json!({"v":4,"command":"saved_tracks"}))?,
            &state,
            &sender,
            &stats,
        )["error"]
            == "busy",
    )?;
    let first = ready(111);
    let restarted = ready(222);
    check(
        dispatch(
            request(json!({"v":4,"command":"select","generation":111,"index":0}))?,
            &restarted,
            &sender,
            &stats,
        )["error"]
            == "stale_selection",
    )?;
    check(
        first.lock().unwrap_or_else(|e| e.into_inner()).generation
            != restarted
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .generation,
    )?;
    let mut proof = Stats::default();
    let mut pcm = playback::State::default();
    pcm.metadata_accepted = true;
    pcm.audio_key_accepted = true;
    pcm.track_changed_matched = true;
    pcm.playing_matched = true;
    pcm.pcm_started = true;
    pcm.pcm_finite = true;
    pcm.pcm_samples = 88200;
    pcm.pcm_nonzero_samples = 2;
    record_selection(&mut proof, 0, &Ok(()), pcm);
    check(
        proof.selected_index == Some(0)
            && proof.selections_completed == 1
            && proof.pcm.pcm_qualified(),
    )?;
    record_selection(
        &mut proof,
        1,
        &Err(Failure::new("playback_cleanup", 4)),
        playback::State::default(),
    );
    check(
        proof.selected_index == Some(0)
            && proof.selections_completed == 1
            && proof.pcm.pcm_qualified()
            && proof.qualification_failed,
    )?;
    check(request(json!({"v":4,"command":"search","query":"x","extra":true})).is_err())?;
    check(request(json!({"v":3,"command":"status"}))?.validate() == Err("unsupported_version"))?;
    check(
        dispatch(
            request(json!({"v":4,"command":"authorize"}))?,
            &ready(333),
            &sender,
            &stats,
        )["error"]
            == "authorization_unqualified",
    )?;
    check(
        reply(&State::new(777), Ok(false))["state"]
            .as_object()
            .is_some_and(|object| object.len() == 12),
    )?;
    Ok(checks)
}
