use super::*;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::{fs::PermissionsExt, net::UnixListener};
use std::sync::{Mutex, atomic::AtomicU64};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "disc-dacp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn publisher(&self, ignore_term: bool) -> PathBuf {
        let path = self.path("avahi-publish");
        fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho $$ > '{}'\necho spawn >> '{}'\n{}printf R\nexec sleep 60\n",
                self.path("args").display(),
                self.path("publisher-pid").display(),
                self.path("attempts").display(),
                if ignore_term { "trap '' TERM\n" } else { "" }
            ),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }
    fn port(&self) -> u16 {
        wait_for(|| {
            fs::read_to_string(self.path("args"))
                .ok()
                .and_then(|s| s.lines().nth(1)?.parse().ok())
        })
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(Instant::now() < end, "fixture deadline");
        thread::sleep(Duration::from_millis(5));
    }
}
fn request(key: &str) -> String {
    format!(
        "GET /ctrl-int/1/{key} HTTP/1.1\r\nHost: 127.0.0.1\r\nActive-Remote: {ACTIVE_REMOTE}\r\n\r\n"
    )
}
fn state(phase: &str, generation: u64) -> State {
    State {
        busy: false,
        load_queued: false,
        playback: Playback {
            phase: phase.into(),
            generation,
            failed: false,
            load_pending: false,
            control_pending: false,
        },
    }
}
#[test]
fn parser_accepts_only_bounded_authenticated_transport_requests() {
    for (name, key) in [
        ("playpause", Key::Toggle),
        ("play", Key::Play),
        ("pause", Key::Pause),
        ("stop", Key::Stop),
        ("nextitem", Key::Next),
        ("previtem", Key::Previous),
    ] {
        assert_eq!(parse_http(request(name).as_bytes()), Ok(key));
    }
    assert_eq!(
        parse_http(
            request("play")
                .replace("Active-Remote:", "aCtIvE-rEmOtE:\t")
                .as_bytes()
        ),
        Ok(Key::Play)
    );
    for bad in [
        request("play").replace("GET", "POST"),
        request("play").replace("1.1", "1.0"),
        request("play").replace("\r\n", "\n"),
        request("play").replace("Host: 127.0.0.1\r\n", ""),
        request("play").replace("Host:", " Host:"),
        request("play").replace("Host:", "Host :"),
        request("play") + "body",
        request("play") + &request("pause"),
        request("play").replace("\r\n\r\n", "\r\nContent-Length: 1\r\n\r\n"),
        request("play").replace("\r\n\r\n", "\r\nTransfer-Encoding: chunked\r\n\r\n"),
        request("play").replace(
            "\r\n\r\n",
            &format!("\r\naCTIVE-rEMOTE: {ACTIVE_REMOTE}\r\n\r\n"),
        ),
        request("play").replace("\r\n\r\n", "\r\nHost: duplicate\r\n\r\n"),
        request("play").replace("Host: 127.0.0.1", "Host: bad\0host"),
        request("play").replace(
            "Host: 127.0.0.1",
            &format!("Host: {}", "x".repeat(HTTP_MAX)),
        ),
        request("play").replace(
            "\r\n\r\n",
            &format!(
                "{}\r\n\r\n",
                (0..17).map(|n| format!("\r\nX{n}: a")).collect::<String>()
            ),
        ),
    ] {
        assert!(
            parse_http(bad.as_bytes()).is_err(),
            "unexpected admission: {bad:?}"
        );
    }
    for token in ["0", "1986535576", "01986535575", "1986535575,1986535575"] {
        assert_eq!(
            parse_http(request("play").replace(ACTIVE_REMOTE, token).as_bytes()),
            Err(403)
        );
    }
    assert_eq!(
        parse_http(
            request("play")
                .replace(&format!("Active-Remote: {ACTIVE_REMOTE}\r\n"), "")
                .as_bytes()
        ),
        Err(403)
    );
    for path in [
        "volumeup",
        "play?x=1",
        "../play",
        "%70lay",
        "play/",
        "play HTTP/1.1",
    ] {
        assert_eq!(parse_http(request(path).as_bytes()), Err(404));
    }
    assert_eq!(
        parse_http(request("unknown").replace(ACTIVE_REMOTE, "0").as_bytes()),
        Err(403)
    );
    assert_eq!(pure_checks().unwrap(), 4);
}
#[test]
fn mapping_and_playback_fences() {
    for (phase, key, expected) in [
        ("playing", Key::Toggle, Some("pause")),
        ("paused", Key::Toggle, Some("resume")),
        ("playing", Key::Pause, Some("pause")),
        ("paused", Key::Pause, None),
        ("playing", Key::Play, None),
        ("paused", Key::Play, Some("resume")),
        ("playing", Key::Stop, Some("pause")),
        ("paused", Key::Stop, None),
        ("playing", Key::Next, Some("next")),
        ("paused", Key::Previous, Some("previous")),
    ] {
        assert_eq!(map(key, &state(phase, 42), 42).unwrap(), expected);
    }
    assert!(map(Key::Next, &state("playing", 1), 42).is_err());
    assert!(map(Key::Next, &state("playing", 0), 0).is_err());
    for phase in [
        "idle", "loading", "stopped", "ended", "failed", "closed", "unknown",
    ] {
        assert!(map(Key::Play, &state(phase, 42), 42).is_err());
    }
    for flag in 0..5 {
        let mut s = state("playing", 42);
        match flag {
            0 => s.busy = true,
            1 => s.load_queued = true,
            2 => s.playback.failed = true,
            3 => s.playback.control_pending = true,
            _ => s.playback.load_pending = true,
        }
        assert!(map(Key::Next, &s, 42).is_err());
    }
}

struct Model {
    instance: String,
    generation: u64,
    phase: String,
    busy: bool,
    accept: bool,
    drop_mutation: bool,
    cancel_on_mutation: Option<Arc<AtomicBool>>,
    stall_mutation: bool,
    requests: Vec<Value>,
}
struct FakeCatalog {
    path: PathBuf,
    model: Arc<Mutex<Model>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl FakeCatalog {
    fn start(dir: &Scratch) -> Self {
        let path = dir.path("catalog.sock");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let model = Arc::new(Mutex::new(Model {
            instance: "0123456789abcdef0123456789abcdef".into(),
            generation: 42,
            phase: "playing".into(),
            busy: false,
            accept: true,
            drop_mutation: false,
            cancel_on_mutation: None,
            stall_mutation: false,
            requests: vec![],
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let m = Arc::clone(&model);
        let s = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            while !s.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                };
                stream
                    .set_read_timeout(Some(Duration::from_millis(500)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_millis(500)))
                    .unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut b = [0];
                    if stream.read(&mut b).ok() != Some(1) {
                        break;
                    }
                    bytes.push(b[0]);
                    if b[0] == b'\n' || bytes.len() > 512 {
                        break;
                    }
                }
                if bytes.is_empty() {
                    continue;
                } // Peer credential refusal before any request.
                let request: Value = serde_json::from_slice(&bytes).unwrap();
                let mut model = m.lock().unwrap();
                model.requests.push(request.clone());
                assert_eq!(request["v"], 8);
                let command = request["command"].as_str().unwrap();
                let reply = match command {
                    "info" => {
                        assert_eq!(request.as_object().unwrap().len(), 2);
                        // Full source-shaped v8 envelopes, including nullable/optional fields.
                        // Shapes: enrollment.rs State/reply/INFO, resident_player.rs
                        // PlaybackView, artwork.rs manifest and v8_fixtures.rs.
                        let mut reply: Value =
                            serde_json::from_str(include_str!("fixtures/dacp-info-v8.json"))
                                .unwrap();
                        reply["info"]["instance_id"] = model.instance.clone().into();
                        reply
                    }
                    "status" => {
                        assert_eq!(request.as_object().unwrap().len(), 2);
                        let mut reply: Value =
                            serde_json::from_str(include_str!("fixtures/dacp-status-v8.json"))
                                .unwrap();
                        reply["state"]["busy"] = model.busy.into();
                        reply["state"]["playback"]["phase"] = model.phase.clone().into();
                        reply["state"]["playback"]["generation"] = model.generation.into();
                        reply
                    }
                    "pause" | "resume" | "next" | "previous" => {
                        assert_eq!(request.as_object().unwrap().len(), 4);
                        assert_eq!(request["generation"], model.generation); // Never helper-local seed (1) or catalog generation (999).
                        assert_eq!(request["instance_id"], model.instance);
                        if let Some(stop) = &model.cancel_on_mutation {
                            stop.store(true, Ordering::Release);
                        }
                        if model.stall_mutation {
                            thread::sleep(Duration::from_millis(450));
                        }
                        if model.drop_mutation {
                            continue;
                        }
                        json!({"v":8,"ok":model.accept,"accepted":model.accept,"error":if model.accept { Value::Null } else { json!("busy") },"state":{}})
                    }
                    _ => panic!("unexpected mutation: {command}"),
                };
                let _ = stream.write_all(format!("{reply}\n").as_bytes());
            }
        });
        Self {
            path,
            model,
            stop,
            worker: Some(worker),
        }
    }
    fn pin(&self) -> Catalog {
        Catalog::pin(
            self.path.clone(),
            unsafe { libc::getpid() },
            unsafe { libc::geteuid() },
            &Budget {
                end: Instant::now() + REQUEST_CAP,
                stop: &self.stop,
            },
        )
        .unwrap()
    }
    fn mutations(&self) -> Vec<String> {
        self.model
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter_map(|v| v["command"].as_str())
            .filter(|s| !matches!(*s, "info" | "status"))
            .map(str::to_owned)
            .collect()
    }
}
impl Drop for FakeCatalog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap();
    }
}
fn http(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}
#[test]
fn loopback_http_catalog_integration_and_no_blind_retry() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    let server = Server::start_with(
        fake.path.clone(),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        dir.publisher(false),
    )
    .unwrap();
    let port = dir.port();
    assert_eq!(
        fs::read_to_string(dir.path("args")).unwrap(),
        format!("--dacp-publish\n{port}\n")
    );
    for key in ["playpause", "pause", "stop", "nextitem", "previtem", "play"] {
        assert!(
            http(port, &request(key))
                .starts_with("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n")
        );
    }
    fake.model.lock().unwrap().phase = "paused".into();
    for key in ["playpause", "play", "pause", "stop"] {
        assert!(http(port, &request(key)).starts_with("HTTP/1.1 204"));
    }
    assert_eq!(
        fake.mutations(),
        [
            "pause", "pause", "pause", "next", "previous", "resume", "resume"
        ]
    );
    let count = fake.model.lock().unwrap().requests.len();
    assert!(
        http(port, &request("nextitem").replace(ACTIVE_REMOTE, "0")).starts_with("HTTP/1.1 403")
    );
    assert!(http(port, &request("volumeup")).starts_with("HTTP/1.1 404"));
    assert!(
        http(port, &request("volumeup").replace(ACTIVE_REMOTE, "0")).starts_with("HTTP/1.1 403")
    );
    assert_eq!(fake.model.lock().unwrap().requests.len(), count);
    fake.model.lock().unwrap().generation = 43;
    assert!(http(port, &request("nextitem")).starts_with("HTTP/1.1 409"));
    assert_eq!(fake.mutations().len(), 7);
    fake.model.lock().unwrap().generation = 42;
    fake.model.lock().unwrap().instance = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
    assert!(http(port, &request("nextitem")).starts_with("HTTP/1.1 409"));
    assert_eq!(fake.mutations().len(), 7);
    fake.model.lock().unwrap().instance = "0123456789abcdef0123456789abcdef".into();
    fake.model.lock().unwrap().busy = true;
    assert!(http(port, &request("nextitem")).starts_with("HTTP/1.1 409"));
    assert_eq!(fake.mutations().len(), 7);
    fake.model.lock().unwrap().busy = false;
    fake.model.lock().unwrap().accept = false;
    assert!(http(port, &request("nextitem")).starts_with("HTTP/1.1 409"));
    assert_eq!(fake.mutations().len(), 8); // One refusal, no retry.
    fake.model.lock().unwrap().drop_mutation = true;
    assert!(http(port, &request("nextitem")).starts_with("HTTP/1.1 409"));
    assert_eq!(fake.mutations().len(), 9); // Uncertain reply also never retried.
    drop(server);
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
}
#[test]
fn fragments_header_timeout_and_cancellation_are_bounded() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    let server = Server::start_with(
        fake.path.clone(),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        dir.publisher(false),
    )
    .unwrap();
    let port = dir.port();
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    for byte in request("nextitem").bytes() {
        stream.write_all(&[byte]).unwrap();
    }
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 204"));
    let mut slow = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    slow.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    slow.write_all(b"GET ").unwrap();
    let started = Instant::now();
    let mut response = String::new();
    slow.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 400"));
    assert!(started.elapsed() < Duration::from_millis(500));
    let _idle = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    let started = Instant::now();
    drop(server);
    assert!(started.elapsed() < Duration::from_millis(300));
    assert_eq!(fake.mutations(), ["next"]);
}
#[test]
fn unix_peer_identity_and_native_generation_are_pinned() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    let stop = AtomicBool::new(false);
    let budget = || Budget {
        end: Instant::now() + Duration::from_millis(150),
        stop: &stop,
    };
    let pinned = fake.pin();
    assert_eq!(pinned.generation, 42);
    assert!(
        Catalog::pin(
            fake.path.clone(),
            unsafe { libc::getpid() } + 1,
            unsafe { libc::geteuid() },
            &budget()
        )
        .is_err()
    );
    assert!(
        Catalog::pin(
            fake.path.clone(),
            unsafe { libc::getpid() },
            unsafe { libc::geteuid() } + 1,
            &budget()
        )
        .is_err()
    );
    fake.model.lock().unwrap().generation = u64::MAX;
    let max = fake.pin();
    assert_eq!(max.generation, u64::MAX);
    assert!(pinned.forward(Key::Next, &budget()).is_err());
    assert!(fake.mutations().is_empty());
    fake.model.lock().unwrap().generation = 0;
    assert!(
        Catalog::pin(
            fake.path.clone(),
            unsafe { libc::getpid() },
            unsafe { libc::geteuid() },
            &budget()
        )
        .is_err()
    );
    for bytes in [
        b"{\"v\":8,\"v\":8,\"ok\":true}".as_slice(),
        b"{}",
        b"{\"v\":8,\"ok\":null}",
    ] {
        assert!(serde_json::from_slice::<MutationReply>(bytes).is_err());
    }
}
#[test]
fn publication_drop_reaps_child_and_escalates_ignored_term() {
    for ignore in [false, true] {
        let dir = Scratch::new();
        let mut p = Publication::start(&dir.publisher(ignore), 12345).unwrap();
        assert_eq!(dir.port(), 12345);
        let pid = p.0.id() as libc::pid_t;
        assert!(p.running());
        let started = Instant::now();
        drop(p);
        assert!(started.elapsed() < Duration::from_millis(500));
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }
    assert!(Publication::start(Path::new("/nonexistent/avahi-publish"), 12345).is_err());
    let mut p = Publication::start(Path::new("/bin/false"), 12345).unwrap();
    wait_for(|| if !p.running() { Some(()) } else { None });
}
#[test]
fn publication_crash_helper() {
    let Some(path) = std::env::var_os("DISC_DACP_CRASH_FIXTURE") else {
        return;
    };
    let dir = PathBuf::from(path);
    let p = Publication::start(&dir.join("avahi-publish"), 12345).unwrap();
    fs::write(dir.join("pid"), p.0.id().to_string()).unwrap();
    std::process::exit(0); // Deliberately bypass every Drop, simulating helper death.
}
#[test]
fn publication_dies_when_helper_exits_without_cleanup() {
    let dir = Scratch::new();
    dir.publisher(false);
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "dacp::tests::publication_crash_helper"])
        .env("DISC_DACP_CRASH_FIXTURE", &dir.0)
        .status()
        .unwrap();
    assert!(status.success());
    let pid = fs::read_to_string(dir.path("pid")).unwrap();
    wait_for(|| match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => Some(()),
        Ok(stat) if stat.split(") ").nth(1)?.starts_with('Z') => Some(()),
        _ => None,
    });
}

#[test]
fn pause_teardown_drains_ack_without_another_native_write() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    let server = Server::start_with(
        fake.path.clone(),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        dir.publisher(false),
    )
    .unwrap();
    let port = dir.port();
    fake.model.lock().unwrap().cancel_on_mutation = Some(Arc::clone(&server.stop));
    assert!(http(port, &request("pause")).starts_with("HTTP/1.1 204"));
    assert!(server.stop.load(Ordering::Acquire));
    drop(server);
    assert_eq!(fake.mutations(), ["pause"]);
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
}
#[test]
fn catalog_reply_size_framing_json_and_timeout_bounds() {
    let valid = "{\"v\":8,\"ok\":true,\"accepted\":true,\"error\":null}";
    let stop = AtomicBool::new(false);
    let mut boundary = valid.to_owned();
    boundary.push_str(&" ".repeat(JSON_MAX - valid.len() - 1));
    boundary.push('\n');
    let mut overflow = boundary.clone();
    overflow.insert(overflow.len() - 1, ' ');
    let duplicate = "{\"v\":8,\"v\":8,\"ok\":true,\"accepted\":true,\"error\":null}\n";
    for (wire, admitted) in [
        (format!("{valid}\n"), true),
        (boundary, true),
        (overflow, false),
        (valid.into(), false),
        (format!("{valid}\n{{}}\n"), false),
        (duplicate.into(), false),
        (format!("{valid}garbage\n"), false),
    ] {
        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        writer.write_all(wire.as_bytes()).unwrap();
        writer.shutdown(std::net::Shutdown::Write).unwrap();
        let result = Catalog::read_reply::<MutationReply>(
            &mut reader,
            &Budget {
                end: Instant::now() + REQUEST_CAP,
                stop: &stop,
            },
        );
        assert_eq!(result.is_ok(), admitted, "reply length {}", wire.len());
    }
    let (mut reader, _writer) = UnixStream::pair().unwrap();
    reader.set_nonblocking(true).unwrap();
    let start = Instant::now();
    assert!(
        Catalog::read_reply::<MutationReply>(
            &mut reader,
            &Budget {
                end: start + HEADER_CAP,
                stop: &stop
            }
        )
        .is_err()
    );
    assert!(start.elapsed() < Duration::from_millis(300));
}
#[test]
fn daemon_absence_outlasts_old_retry_limit_and_recovers_on_same_port() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    let publisher = dir.publisher(false);
    let script = fs::read_to_string(&publisher).unwrap().replace(
        "printf R",
        &format!(
            "if [ ! -e '{}' ]; then exit 1; fi\nprintf R",
            dir.path("daemon-up").display()
        ),
    );
    fs::write(&publisher, script).unwrap();
    let server = Server::start_with(
        fake.path.clone(),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        publisher,
    )
    .unwrap();
    let port = dir.port();
    thread::sleep(Duration::from_millis(2200)); // Old implementation already exhausted.
    assert!(!server.thread.as_ref().unwrap().is_finished());
    assert!(http(port, &request("play")).starts_with("HTTP/1.1 204"));
    fs::write(dir.path("daemon-up"), "").unwrap();
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        if fs::read_to_string(dir.path("publisher-pid"))
            .ok()
            .and_then(|p| p.trim().parse::<i32>().ok())
            .is_some_and(|p| unsafe { libc::kill(p, 0) } == 0)
        {
            break;
        }
        assert!(Instant::now() < end);
        thread::sleep(TICK);
    }
    assert_eq!(dir.port(), port);
    assert!(http(port, &request("nextitem")).starts_with("HTTP/1.1 204"));
    drop(server);
}

#[test]
fn publication_recovery_is_bounded_and_cancellable() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    let publisher = dir.publisher(false);
    let script = fs::read_to_string(&publisher)
        .unwrap()
        .replace("printf R\nexec sleep 60", "exit 7");
    fs::write(&publisher, script).unwrap();
    let server = Server::start_with(
        fake.path.clone(),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        publisher,
    )
    .unwrap();
    let port = dir.port();
    let end = Instant::now() + PUBLISH_CAP + Duration::from_secs(2);
    while !server.thread.as_ref().unwrap().is_finished() {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(50));
    }
    let attempts = fs::read_to_string(dir.path("attempts"))
        .unwrap()
        .lines()
        .count();
    assert!((10..=20).contains(&attempts));
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
    drop(server);
    let server = Server::start_with(
        dir.path("absent.sock"),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        dir.publisher(false),
    )
    .unwrap();
    thread::sleep(Duration::from_millis(50));
    let start = Instant::now();
    drop(server);
    assert!(start.elapsed() < Duration::from_millis(300));
}

#[test]
fn slow_native_gets_http_refusal_within_stock_timeout_without_retry() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    let server = Server::start_with(
        fake.path.clone(),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        dir.publisher(false),
    )
    .unwrap();
    let port = dir.port();
    fake.model.lock().unwrap().stall_mutation = true;
    let started = Instant::now();
    assert!(http(port, &request("nextitem")).starts_with("HTTP/1.1 409"));
    assert!(started.elapsed() < Duration::from_millis(500));
    assert_eq!(fake.mutations(), ["next"]);
    drop(server);
}

// BusyBox 1.36 networking/wget.c:1156-1214 emits no Accept header.
// https://github.com/mirror/busybox/blob/1_36_stable/networking/wget.c
fn wget_request(port: u16) -> String {
    format!(
        "GET /ctrl-int/1/nextitem HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUser-Agent: Wget\r\nConnection: close\r\nActive-Remote: {ACTIVE_REMOTE}\r\n\r\n"
    )
}
#[test]
fn real_shaped_v8_replies_and_exact_busybox_wget_request() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    let catalog = fake.pin();
    assert_eq!(catalog.generation, 42);
    let server = Server::start_with(
        fake.path.clone(),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        dir.publisher(false),
    )
    .unwrap();
    let port = dir.port();
    assert_eq!(parse_http(wget_request(port).as_bytes()), Ok(Key::Next));
    assert!(http(port, &wget_request(port)).starts_with("HTTP/1.1 204"));
    assert_eq!(fake.mutations(), ["next"]);
    // Forward refusal must not end the listener/publication or retry a mutation.
    fake.model.lock().unwrap().accept = false;
    assert!(http(port, &wget_request(port)).starts_with("HTTP/1.1 409"));
    fake.model.lock().unwrap().accept = true;
    assert!(http(port, &wget_request(port)).starts_with("HTTP/1.1 204"));
    assert_eq!(fake.mutations(), ["next", "next", "next"]);
    assert!(!server.thread.as_ref().unwrap().is_finished());
    // Future nullable position fields are ignored, just like unknown library/art.
    let mut reply: Value =
        serde_json::from_str(include_str!("fixtures/dacp-status-v8.json")).unwrap();
    reply["state"]["playback"]["position_ms"] = Value::Null;
    assert!(serde_json::from_value::<StatusReply>(reply).is_ok());
}
#[test]
fn start_waits_through_transitions_and_new_session_repins() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    fake.model.lock().unwrap().phase = "stopping".into();
    let publisher = dir.publisher(false);
    let server = Server::start_with(
        fake.path.clone(),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        publisher.clone(),
    )
    .unwrap();
    // Each pre-playing/transition state is observed without killing this START.
    for phase in ["stopping", "stopped", "idle", "ended", "loading"] {
        fake.model.lock().unwrap().phase = phase.into();
        let before = fake.model.lock().unwrap().requests.len();
        wait_for(|| (fake.model.lock().unwrap().requests.len() > before + 1).then_some(()));
        assert!(!dir.path("args").exists());
    }
    {
        let mut m = fake.model.lock().unwrap();
        m.generation = 43;
        m.phase = "playing".into();
        m.busy = true;
    }
    thread::sleep(Duration::from_millis(100));
    assert!(!dir.path("args").exists());
    fake.model.lock().unwrap().busy = false;
    let port = dir.port();
    assert!(http(port, &request("nextitem")).starts_with("HTTP/1.1 204"));
    fake.model.lock().unwrap().generation = 44;
    assert!(http(port, &request("nextitem")).starts_with("HTTP/1.1 409"));
    drop(server);
    fs::remove_file(dir.path("args")).unwrap();
    fake.model.lock().unwrap().phase = "paused".into();
    let next = Server::start_with(
        fake.path.clone(),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        publisher,
    )
    .unwrap();
    let port = dir.port();
    assert!(http(port, &request("play")).starts_with("HTTP/1.1 204"));
    assert_eq!(fake.mutations(), ["next", "resume"]);
    drop(next);
}

#[test]
fn pin_timeout_and_cancellation_preserve_generation_fence() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    fake.model.lock().unwrap().phase = "loading".into();
    let stop = AtomicBool::new(false);
    let start = Instant::now();
    assert!(
        Catalog::pin(
            fake.path.clone(),
            unsafe { libc::getpid() },
            unsafe { libc::geteuid() },
            &Budget {
                end: start + Duration::from_millis(150),
                stop: &stop
            }
        )
        .is_err()
    );
    assert!(start.elapsed() < Duration::from_millis(400));
    assert!(fake.mutations().is_empty());
    stop.store(true, Ordering::Release);
    let start = Instant::now();
    assert!(
        Catalog::pin(
            fake.path.clone(),
            unsafe { libc::getpid() },
            unsafe { libc::geteuid() },
            &Budget {
                end: start + PIN_CAP,
                stop: &stop
            }
        )
        .is_err()
    );
    assert!(start.elapsed() < Duration::from_millis(50));
}

#[test]
fn publication_restart_keeps_listener_port_and_pinned_generation() {
    let dir = Scratch::new();
    let fake = FakeCatalog::start(&dir);
    let server = Server::start_with(
        fake.path.clone(),
        unsafe { libc::getpid() },
        unsafe { libc::geteuid() },
        dir.publisher(false),
    )
    .unwrap();
    let port = dir.port();
    let pid: i32 = wait_for(|| {
        // The shell can create/truncate the PID file before writing it, and
        // must record this first spawn before the test kills it.
        let pid = fs::read_to_string(dir.path("publisher-pid"))
            .ok()?
            .trim()
            .parse()
            .ok()?;
        (fs::read_to_string(dir.path("attempts"))
            .ok()?
            .lines()
            .count()
            == 1)
            .then_some(pid)
    });
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    wait_for(|| {
        (fs::read_to_string(dir.path("attempts"))
            .ok()?
            .lines()
            .count()
            == 2)
            .then_some(())
    });
    assert_eq!(dir.port(), port);
    assert!(http(port, &wget_request(port)).starts_with("HTTP/1.1 204"));
    fake.model.lock().unwrap().generation = 43;
    assert!(http(port, &wget_request(port)).starts_with("HTTP/1.1 409"));
    assert_eq!(fake.mutations(), ["next"]);
    drop(server);
}

#[test]
fn panic_diagnostic_helper() {
    if std::env::var_os("DISC_DACP_PANIC_FIXTURE").is_none() {
        return;
    }
    std::panic::set_hook(Box::new(|_| {})); // Same silent hook as helper main.
    assert_eq!(guarded("request", || panic!("private payload")), None::<()>);
    assert_eq!(guarded("request", || 204), Some(204)); // Boundary remains usable.
    assert_eq!(guarded("worker", || panic!("private payload")), None::<()>);
}
#[test]
fn panic_diagnostics_are_json_bounded_and_do_not_expose_payload() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "dacp::tests::panic_diagnostic_helper"])
        .env("DISC_DACP_PANIC_FIXTURE", "1")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.contains("private payload"));
    assert_eq!(stderr.lines().count(), 2);
    for (line, phase) in stderr.lines().zip(["request", "worker"]) {
        assert!(line.len() < 160);
        let value: Value = serde_json::from_str(line).unwrap();
        assert_eq!(
            value,
            json!({"event":"disc_dacp_v1", "phase":phase, "result":"panic", "code":0})
        );
    }
}

#[test]
fn pin_diagnostic_helper() {
    if std::env::var_os("DISC_DACP_PIN_LOG_FIXTURE").is_some() {
        pin_diagnostic("refused", &state("private untrusted phase", 73));
    }
}

#[test]
fn pin_refusal_diagnostic_has_generation_and_whitelisted_phase() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "dacp::tests::pin_diagnostic_helper"])
        .env("DISC_DACP_PIN_LOG_FIXTURE", "1")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.contains("private"));
    assert!(stderr.len() < 400);
    let value: Value = serde_json::from_str(stderr.trim()).unwrap();
    assert_eq!(value["phase"], "pin");
    assert_eq!(value["result"], "refused");
    assert_eq!(value["playback_phase"], "unknown");
    assert_eq!(value["generation"], 73);
    for field in [
        "busy",
        "load_queued",
        "load_pending",
        "control_pending",
        "failed",
    ] {
        assert_eq!(value[field], false);
    }
}

#[test]
fn live_publisher_without_readiness_is_not_established_and_cancels() {
    let dir = Scratch::new();
    let script = dir.publisher(false);
    fs::write(
        &script,
        fs::read_to_string(&script)
            .unwrap()
            .replace("printf R", ":"),
    )
    .unwrap();
    let mut child = Publication::start(&script, 12345).unwrap();
    assert_eq!(dir.port(), 12345);
    assert!(child.running());
    assert!(!child.ready().unwrap());
    let start = Instant::now();
    drop(child);
    assert!(start.elapsed() < Duration::from_millis(300));
}

#[test]
fn publication_closed_stdout_is_retired_even_while_child_lives() {
    for ready_first in [false, true] {
        let dir = Scratch::new();
        let publisher = dir.publisher(false);
        let script = fs::read_to_string(&publisher).unwrap().replace(
            "printf R\nexec sleep 60", if ready_first {
                "printf R\nsleep 0.05\nexec 1>&-\nexec sleep 60"
            } else { "exec 1>&-\nexec sleep 60" });
        fs::write(&publisher, script).unwrap();
        let mut child = Publication::start(&publisher, 12345).unwrap();
        if ready_first { wait_for(|| child.ready().unwrap().then_some(())); }
        wait_for(|| child.ready().is_err().then_some(()));
        assert!(child.running());
        // This EOF is permanently readable; the server must remove its poll arm.
        let pid = child.0.id() as libc::pid_t;
        drop(child);
        assert_eq!(unsafe {libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG)}, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
    }
}
