//! Artwork admission with synthetic metadata and local socket pairs.
use super::*;
use librespot_protocol::metadata::{Image, ImageGroup, image::Size};
fn pair() -> catalog::artwork::ImagePair {
    catalog::artwork::ImagePair::from_group(Some(&ImageGroup {
        image: vec![Image {
            file_id: Some(vec![1; 20]),
            size: Some(protobuf::EnumOrUnknown::new(Size::SMALL)),
            ..Default::default()
        }],
        ..Default::default()
    }))
}
fn state() -> State {
    let mut s = State::new("a".repeat(32), 7);
    s.artwork = catalog::artwork::Engine::new(true);
    s.grant_present = true;
    s.busy = false;
    s.phase = "ready";
    s
}
fn request(instance: &str, generation: u64) -> Value {
    json!({
        "v": 7, "command": "art_get", "instance_id": instance, "generation": generation,
        "art_epoch": 1, "image_id": "b".repeat(32), "size": 64, "offset": 0, "request_id": 0
    })
}
fn art_value(value: Value, shared: &Shared) -> Value {
    let raw = serde_json::to_vec(&value).unwrap();
    let Incoming::Art(request) = parse_incoming(&raw).unwrap() else {
        panic!("expected artwork request")
    };
    serde_json::from_slice(&artwork_reply(request, shared).encode().unwrap()).unwrap()
}
fn info(enabled: bool) -> Value {
    let mut state = state();
    // The queue actor tests cover the combined capabilities.
    state.queue.enabled = false;
    state.artwork = catalog::artwork::Engine::new(enabled);
    let shared = Arc::new(Mutex::new(state));
    let (jobs, mut rx) = mpsc::channel(1);
    let (controls, _) = mpsc::channel(1);
    let (cancel, _) = watch::channel(None);
    let response = dispatch(
        serde_json::from_value(json!({"v":7,"command":"info"})).unwrap(),
        &shared,
        &jobs,
        &controls,
        &cancel,
        &Arc::new(Mutex::new(Stats::default())),
    );
    assert!(rx.try_recv().is_err());
    response
}
#[test]
fn disabled_art_preserves_base_capabilities_without_art() {
    assert_eq!(
        info(false),
        json!({"v":7,"ok":true,"accepted":false,"error":null,
        "info":{"client_id":CLIENT,"pairing_url":crate::protocol::PAIRING_URL,
        "backend":"native","instance_id":"a".repeat(32),"capabilities":{"page":20,"position":1,"search_categories":1,"recent":1,"filter":1,"lyrics":1,"seek":1}}})
    );
}
#[test]
fn enabled_art_merges_its_capability_with_v8() {
    let response = info(true);
    assert_eq!(response["info"].as_object().unwrap().len(), 5);
    let mut expected = info(false);
    expected["info"]["capabilities"]["art"] = json!(1);
    assert_eq!(response, expected);
}
async fn expect_art_error(request: &Value, version: u8, error: &str) {
    let raw = serde_json::to_vec(request).unwrap();
    assert_eq!(
        qualification::wire_reply(&raw).await.unwrap(),
        json!({"v":version,"ok":false,"accepted":false,"error":error,"art":null}),
        "{request}"
    );
}

#[tokio::test]
async fn malformed_art_rpc_has_closed_reply_without_account_state() {
    let mut invalid = request(&"a".repeat(32), 7);
    invalid["v"] = json!(6);
    expect_art_error(&invalid, 7, "invalid_request").await;
}

#[tokio::test]
async fn strict_rpc_rejects_paths_urls_nulls_and_unknown_fields() {
    for v in [7, 8] {
        // A well-formed request reaches the generation check without needing a session.
        let mut get = request(&"a".repeat(32), 6);
        get["v"] = json!(v);
        expect_art_error(&get, v, "stale_catalog").await;
        for (key, value) in [
            ("path", json!("/tmp/x")),
            ("url", json!("https://example.test")),
            ("size", Value::Null),
            ("image_id", json!("../x")),
            ("offset", json!(1)),
            ("size", json!(640)),
            ("request_id", Value::Null),
        ] {
            let mut invalid = get.clone();
            invalid[key] = value;
            expect_art_error(&invalid, v, "invalid_request").await;
        }
    }
}

#[tokio::test]
async fn cancellation_shape_is_fixed_and_never_accepts_image_fields() {
    for v in [7, 8] {
        let mut cancel = json!({
            "v":v, "command":"art_cancel", "instance_id":"a".repeat(32),
            "generation":6, "art_epoch":1, "request_id":1
        });
        expect_art_error(&cancel, v, "stale_catalog").await;
        cancel["image_id"] = json!("b".repeat(32));
        expect_art_error(&cancel, v, "invalid_request").await;
    }
}
#[test]
fn art_rpc_refuses_stale_bindings_and_absent_session_before_download() {
    let shared = Arc::new(Mutex::new(state()));
    assert_eq!(
        art_value(request(&"f".repeat(32), 7), &shared)["error"],
        "stale_instance"
    );
    assert_eq!(
        art_value(request(&"a".repeat(32), 6), &shared)["error"],
        "stale_catalog"
    );
    assert_eq!(
        art_value(request(&"a".repeat(32), 7), &shared)["error"],
        "art_unavailable"
    );
    assert_eq!(shared.lock().unwrap().generation, 7);
}
#[test]
fn legacy_rows_stay_unchanged_and_private_images_are_never_serialized() {
    let row = Row {
        art: pair(),
        uri: "synthetic-uri".into(),
        title: "Synthetic".into(),
        artist: "Fixture".into(),
        duration_ms: Some(100),
    };
    assert_eq!(
        serde_json::to_value(&row).unwrap(),
        json!({"uri":"synthetic-uri","title":"Synthetic","artist":"Fixture"})
    );
    let mut s = state();
    s.tracks_mut().push(row);
    s.library_art = vec![pair()];
    s.context_art = pair();
    let serialized = serde_json::to_value(&s).unwrap();
    for key in ["artwork", "library_art", "context_art"] {
        assert!(serialized.get(key).is_none());
    }
    assert!(reply(&mut s, Ok(false))["state"].get("art").is_none());
}
#[test]
fn manifest_uses_context_kind_and_clear_shutdown_retire_art() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _enter = runtime.enter();
    // Session construction establishes local memory only; no connect/auth/request is called.
    let mut s = state();
    s.active_session = Some(librespot_core::Session::new(
        librespot_core::config::SessionConfig::default(),
        None,
    ));
    s.tracks_mut().push(Row {
        art: pair(),
        uri: String::new(),
        title: String::new(),
        artist: String::new(),
        duration_ms: None,
    });
    let first = artwork_manifest(&mut s).unwrap();
    assert_eq!(first["rows"].as_array().unwrap().len(), 1);
    s.library = Some(Arc::new(catalog::library_browser::View {
        filter_root: None,
        view: "albums",
        title: "Albums".into(),
        entries: Vec::new(),
        can_previous: false,
        can_back: false,
        scanning: false,
    }));
    assert!(
        artwork_manifest(&mut s).unwrap()["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    s.library_art = vec![pair()];
    s.context_art = pair();
    let context = artwork_manifest(&mut s).unwrap();
    assert_eq!(context["rows"][0]["index"], 0);
    assert!(!context["context"].is_null());
    let playback = serde_json::to_value(&s.playback).unwrap();
    let epoch = s.artwork.epoch();
    s.clear();
    assert!(s.library_art.is_empty());
    assert!(artwork_manifest(&mut s).unwrap()["context"].is_null());
    assert_eq!(s.generation, 8);
    assert_eq!(serde_json::to_value(&s.playback).unwrap(), playback);
    s.fence_shutdown();
    assert!(s.artwork.epoch() > epoch);
    assert!(artwork_manifest(&mut s).is_none());
}

#[tokio::test]
async fn chunk_reads_only_use_advertised_handles_and_retire_hidden_rows() {
    let mut s = state();
    s.active_session = Some(librespot_core::Session::new(SessionConfig::default(), None));
    s.tracks_mut().push(Row {
        art: pair(), uri: String::new(), title: String::new(), artist: String::new(), duration_ms: None,
    });
    s.artwork.seed_cover(bytes::Bytes::from(vec![7; 4000]));
    let shared = Arc::new(Mutex::new(s));
    let unknown = art_value(request(&"a".repeat(32), 7), &shared);
    assert_eq!(unknown["error"], "art_unavailable");
    let id = {
        let mut s = shared.lock().unwrap();
        assert_eq!(s.artwork.reference_count(), 0, "a chunk request must not mint handles");
        artwork_manifest(&mut s).unwrap()["rows"][0]["image_id"].as_str().unwrap().to_owned()
    };
    let get = |offset, token| {
        let mut value = request(&"a".repeat(32), 7);
        value["image_id"] = id.clone().into();
        value["offset"] = json!(offset);
        value["request_id"] = json!(token);
        art_value(value, &shared)
    };
    let first = get(0, 0);
    assert_eq!(first["art"]["data_b64"], openssl::base64::encode_block(&[7; 3072]));
    let token = first["art"]["request_id"].as_u64().unwrap();
    shared.lock().unwrap().busy = true;
    assert_eq!(get(3072, token)["error"], "art_unavailable");
    let mut s = shared.lock().unwrap();
    assert_eq!(s.artwork.reference_count(), 0);
    s.busy = false;
    assert_ne!(artwork_manifest(&mut s).unwrap()["rows"][0]["image_id"], id);
}
