//! Pure v7 admission fixtures; no session, account, socket or audio runtime.
use super::*;
fn request(command: &str, index: Option<u8>) -> Request {
    let mut value = json!({"v":7,"command":command,"instance_id":"0123456789abcdef0123456789abcdef","generation":10});
    if let Some(index) = index {
        value["index"] = json!(index);
    }
    serde_json::from_value(value).unwrap()
}
fn ready() -> Shared {
    let mut state = State::new("0123456789abcdef0123456789abcdef".into(), 10);
    state.grant_present = true;
    state.busy = false;
    state.phase = "ready";
    state.playback_enabled = true;
    Arc::new(Mutex::new(state))
}
fn run(request: Request, state: &Shared) -> (Value, Option<Job>) {
    let (jobs, mut rx) = mpsc::channel(1);
    let (controls, _) = mpsc::channel(1);
    let (cancel, _) = watch::channel(None);
    let result = dispatch(
        request,
        state,
        &jobs,
        &controls,
        &cancel,
        &Arc::new(Mutex::new(Stats::default())),
    );
    (result, rx.try_recv().ok())
}
#[test]
fn library_commands_require_instance_generation_and_only_open_accepts_index() {
    for command in [
        "library_playlists",
        "library_albums",
        "library_next",
        "library_previous",
        "library_back",
    ] {
        assert!(request(command, None).validate().is_ok());
        assert!(request(command, Some(0)).validate().is_err());
        let mut value = request(command, None);
        value.instance_id = None;
        assert!(value.validate().is_err());
        let mut value = request(command, None);
        value.generation = None;
        assert!(value.validate().is_err());
        let mut value = request(command, None);
        value.offset = Some(0);
        assert!(value.validate().is_err());
    }
    assert!(request("library_open", Some(4)).validate().is_ok());
    assert!(request("library_open", None).validate().is_err());
    assert!(request("library_open", Some(catalog::ROWS as u8)).validate().is_err());
}
#[test]
fn library_root_admission_bumps_catalog_once_without_touching_playback() {
    let state = ready();
    let before = serde_json::to_value(&state.lock().unwrap().playback).unwrap();
    let (reply, job) = run(request("library_albums", None), &state);
    assert_eq!(reply["accepted"], true);
    assert_eq!(reply["state"]["generation"], 11);
    assert_eq!(reply["state"]["playback"], before);
    assert_eq!(reply["state"]["phase"], "library_loading");
    assert!(matches!(
        job,
        Some(Job::Library(LibraryJob {
            action: catalog::library_browser::Action::Albums,
            generation: 11,
            ..
        }))
    ));
    let (reply, job) = run(request("library_albums", None), &state);
    assert_eq!(reply["error"], "busy");
    assert!(job.is_none());
}
#[test]
fn stale_bindings_absent_grant_and_unavailable_navigation_are_refused() {
    let state = ready();
    let mut value = request("library_playlists", None);
    value.generation = Some(9);
    assert_eq!(run(value, &state).0["error"], "stale_catalog");
    let mut value = request("library_playlists", None);
    value.instance_id = Some("f".repeat(32));
    assert_eq!(run(value, &state).0["error"], "stale_instance");
    assert_eq!(
        run(request("library_next", None), &state).0["error"],
        "library_unavailable"
    );
    state.lock().unwrap().grant_present = false;
    assert_eq!(
        run(request("library_albums", None), &state).0["error"],
        "setup_required"
    );
}
#[test]
fn root_entries_open_by_bound_index_but_never_become_playable_tracks() {
    let state = ready();
    state.lock().unwrap().library = Some(Arc::new(catalog::library_browser::View {
        filter_root: None,
        view: "albums",
        title: "Albums".into(),
        entries: vec![catalog::library_browser::EntryView {
            title: "Synthetic album".into(),
            artist: String::new(),
            kind: "album",
        }],
        can_previous: false,
        can_back: false,
        scanning: false,
    }));
    // Even an accidentally retained track row cannot make a container SELECT valid.
    state.lock().unwrap().tracks_mut().push(Row {
        art: Default::default(),
        uri: "spotify:track:0000000000000000000001".into(),
        title: String::new(),
        artist: String::new(),
        duration_ms: None,
    });
    let select: Request =
        serde_json::from_value(json!({"v":7,"command":"select","generation":10,"index":0}))
            .unwrap();
    assert_eq!(run(select, &state).0["error"], "stale_selection");
    assert_eq!(
        run(request("library_open", Some(1)), &state).0["error"],
        "invalid_page"
    );
    let (reply, job) = run(request("library_open", Some(0)), &state);
    assert_eq!(reply["accepted"], true);
    assert!(matches!(
        job,
        Some(Job::Library(LibraryJob {
            action: catalog::library_browser::Action::Open(0),
            ..
        }))
    ));
}
#[test]
fn old_status_shape_is_unchanged_when_library_absent_and_clear_removes_it() {
    let state = ready();
    assert!(
        serde_json::to_value(&*state.lock().unwrap())
            .unwrap()
            .get("library")
            .is_none()
    );
    state.lock().unwrap().library = Some(Arc::new(catalog::library_browser::View {
        filter_root: None,
        view: "albums",
        title: "Albums".into(),
        entries: Vec::new(),
        can_previous: false,
        can_back: false,
        scanning: false,
    }));
    state.lock().unwrap().clear();
    assert!(state.lock().unwrap().library.is_none());
}

#[test]
fn library_track_durations_require_verified_context_and_current_bindings() {
    let shared = ready();
    let mut state = shared.lock().unwrap();
    state.offset = 5;
    state.tracks_mut().push(Row {
        art: Default::default(),
        uri: "spotify:track:0000000000000000000001".into(),
        title: "Synthetic track".into(),
        artist: "Synthetic artist".into(),
        duration_ms: Some(29_000),
    });
    let mut value = request("track_durations", None);
    value.offset = Some(5);
    for view in ["playlist", "album", "tracks", "track"] {
        state.library = Some(Arc::new(catalog::library_browser::View {
        filter_root: None,
            view,
            title: "Synthetic context".into(),
            entries: Vec::new(),
            can_previous: false,
            can_back: true,
            scanning: false,
        }));
        assert!(!state.paging_qualified);
        let before = serde_json::to_value(&*state).unwrap();
        assert_eq!(
            track_durations_reply(&value, &state),
            json!({
                "v":7,"ok":true,"accepted":false,"error":null,
                "track_durations":{"schema_version":1,"generation":10,"offset":5,
                    "rows":[{"index":0,"duration_ms":29000}]}
            })
        );
        assert_eq!(serde_json::to_value(&*state).unwrap(), before);
        for stale in ["instance", "generation", "offset"] {
            let mut changed = request("track_durations", None);
            changed.offset = Some(5);
            match stale {
                "instance" => changed.instance_id = Some("f".repeat(32)),
                "generation" => changed.generation = Some(9),
                _ => changed.offset = Some(0),
            }
            assert_eq!(
                track_durations_reply(&changed, &state)["error"],
                "stale_catalog"
            );
        }
        state.busy = true;
        assert_eq!(track_durations_reply(&value, &state)["ok"], false);
        state.busy = false;
        state.phase = "library_loading";
        assert_eq!(track_durations_reply(&value, &state)["ok"], false);
        state.phase = "ready";
        state.error = Some("library_unavailable");
        assert_eq!(track_durations_reply(&value, &state)["ok"], false);
        state.error = None;
        state.grant_present = false;
        assert_eq!(track_durations_reply(&value, &state)["ok"], false);
        state.grant_present = true;
        Arc::make_mut(state.library.as_mut().unwrap()).scanning = true;
        assert_eq!(track_durations_reply(&value, &state)["ok"], false);
    }
    // A legacy paging flag and retained track can never qualify a container.
    state.paging_qualified = true;
    for view in ["playlists", "albums", "search", "artists", "artist", "recent", "unknown"] {
        let page = Arc::make_mut(state.library.as_mut().unwrap());
        page.view = view;
        page.scanning = false;
        assert_eq!(
            track_durations_reply(&value, &state)["error"],
            "track_durations_unavailable"
        );
    }
    let page = Arc::make_mut(state.library.as_mut().unwrap());
    page.view = "album";
    page.entries.push(catalog::library_browser::EntryView {
        title: "Synthetic album".into(),
        artist: String::new(),
        kind: "album",
    });
    assert_eq!(track_durations_reply(&value, &state)["ok"], false);
    state.library = None;
    assert_eq!(track_durations_reply(&value, &state)["ok"], true);
    state.paging_qualified = false;
    assert_eq!(track_durations_reply(&value, &state)["ok"], false);
}

fn filter_request() -> Request {
    serde_json::from_value(json!({"v":8,"command":"library_filter","instance_id":"0123456789abcdef0123456789abcdef","generation":10,"root":"liked","query":"water"})).unwrap()
}
#[test]
fn v85_filter_admission_fences_validation_and_last_good_window() {
    for root in ["liked","albums","playlists"] {
        let mut value=serde_json::to_value(json!({"v":8,"command":"library_filter","instance_id":"0123456789abcdef0123456789abcdef","generation":10,"root":root,"query":"water"})).unwrap();
        let parsed:Request=serde_json::from_value(value.clone()).unwrap();assert!(parsed.validate().is_ok());
        for key in ["root","query","instance_id","generation"] {
            let mut missing=value.clone();missing.as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<Request>(missing).unwrap().validate().is_err());
        }
        value["root"]=json!("recent");assert!(serde_json::from_value::<Request>(value).is_err());
    }
    for query in ["", "  ", "a\nb", "a\u{7f}", &"é".repeat(49)] {
        let mut value=filter_request();value.query=Some(query.into());assert!(value.validate().is_err());
    }
    let mut value=filter_request();value.query=Some("é".repeat(48));assert!(value.validate().is_ok());
    for version in [7,9] {let mut value=filter_request();value.v=version;assert!(value.validate().is_err());}
    let state=ready();
    let mut value=filter_request();value.generation=Some(9);assert_eq!(run(value,&state).0["error"],"stale_catalog");
    let mut value=filter_request();value.instance_id=Some("f".repeat(32));assert_eq!(run(value,&state).0["error"],"stale_instance");
    state.lock().unwrap().tracks_mut().push(Row{uri:"spotify:track:0000000000000000000001".into(),title:"Last good".into(),artist:String::new(),art:Default::default(),duration_ms:None});
    let (reply,job)=run(filter_request(),&state);
    assert_eq!(reply["accepted"],true);assert_eq!(reply["state"]["generation"],11);
    assert_eq!(reply["state"]["tracks"][0]["title"],"Last good");
    assert!(matches!(job,Some(Job::Library(LibraryJob{action:catalog::library_browser::Action::Filter(catalog::library_browser::FilterRoot::Liked,_),generation:11,..}))));
    let mut unrelated=request("library_albums",None);unrelated.root=Some(catalog::library_browser::FilterRoot::Albums);assert!(unrelated.validate().is_err());
    let info=run(serde_json::from_value(json!({"v":8,"command":"info"})).unwrap(),&ready()).0;
    assert_eq!(info["info"]["capabilities"]["filter"],1);
}

#[test]
fn v85_completed_filter_result_discarded_after_generation_or_instance_change() {
    for change in ["generation", "instance", "closed"] {
        let shared = ready();
        let (_, job) = run(filter_request(), &shared);
        let Some(Job::Library(job)) = job else { panic!("filter was not admitted") };
        let mut status = shared.lock().unwrap();
        assert!(library_result_current(&status, &job).is_ok());
        match change {
            "generation" => status.generation += 1,
            "instance" => status.instance = "f".repeat(32),
            _ => status.mutations_closed = true,
        }
        let before = (status.generation, status.instance.clone(), status.tracks.len());
        assert!(matches!(library_result_current(&status, &job), Err(error) if error.phase == "library_stale"));
        assert_eq!((status.generation, status.instance.clone(), status.tracks.len()), before);
    }
}
