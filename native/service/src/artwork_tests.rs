use super::*;
use serde_json::json;
use librespot_protocol::metadata::Image;
use protobuf::EnumOrUnknown;
fn pair() -> ImagePair {
    ImagePair {
        small: Some([1; 20]),
        default: Some([2; 20]),
    }
}
fn group(side: i32, size: Option<Size>, id: Vec<u8>) -> ImageGroup {
    ImageGroup {
        image: vec![Image {
            file_id: Some(id),
            size: size.map(EnumOrUnknown::new),
            width: Some(side),
            height: Some(side),
            ..Default::default()
        }],
        ..Default::default()
    }
}
fn req(id: &str, size: u16, offset: u32, request_id: u64, epoch: u64) -> Request {
    serde_json::from_value(json!({"v":7,"command":"art_get","instance_id":"a".repeat(32),"generation":7,"art_epoch":epoch,"image_id":id,"size":size,"offset":offset,"request_id":request_id})).unwrap()
}
fn engine() -> (Engine, String) {
    let mut e = Engine::new(true);
    let v = e.manifest(7, &[pair()], ImagePair::default(), 0, false, false);
    let id = v["rows"][0]["image_id"].as_str().unwrap().to_owned();
    (e, id)
}
fn png(side: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(13u32.to_be_bytes());
    v.extend(b"IHDR");
    v.extend(side.to_be_bytes());
    v.extend(side.to_be_bytes());
    v.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
    v
}
fn jpeg(side: u16, marker: u8) -> Vec<u8> {
    let mut v = vec![0xff, 0xd8, 0xff, marker, 0, 8, 8];
    v.extend(side.to_be_bytes());
    v.extend(side.to_be_bytes());
    v.push(1);
    v
}
#[test]
fn image_metadata_selects_only_small_default_and_preserves_missing() {
    assert!(ImagePair::from_group(None).empty());
    let mut g = group(64, Some(Size::SMALL), vec![1; 20]);
    g.image
        .extend(group(300, Some(Size::DEFAULT), vec![2; 20]).image);
    let p = ImagePair::from_group(Some(&g));
    assert!(p == pair());
    assert!(
        ImagePair::from_group(Some(&group(64, None, vec![1; 20])))
            .small
            .is_some()
    );
    assert!(ImagePair::from_group(Some(&group(640, Some(Size::LARGE), vec![1; 20]))).empty());
}
#[test]
fn malformed_conflicting_and_excessive_metadata_has_no_art() {
    for id in [vec![], vec![1; 16], vec![1; 21], vec![0; 20]] {
        assert!(ImagePair::from_group(Some(&group(64, Some(Size::SMALL), id))).empty());
    }
    assert!(ImagePair::from_group(Some(&group(300, Some(Size::SMALL), vec![1; 20]))).empty());
    let mut g = group(64, Some(Size::SMALL), vec![1; 20]);
    g.image
        .extend(group(64, Some(Size::SMALL), vec![2; 20]).image);
    assert!(ImagePair::from_group(Some(&g)).empty());
    g.image = vec![g.image[0].clone(); 17];
    assert!(ImagePair::from_group(Some(&g)).empty());
}
#[test]
fn strict_rpc_rejects_paths_urls_nulls_and_unknown_fields() {
    let good = json!({"v":7,"command":"art_get","instance_id":"a".repeat(32),"generation":7,"art_epoch":1,"image_id":"b".repeat(32),"size":64,"offset":0,"request_id":0});
    assert!(parse(&serde_json::to_vec(&good).unwrap()).unwrap().is_ok());
    for (key, value) in [
        ("path", json!("/tmp/x")),
        ("url", json!("https://example.test")),
        ("size", Value::Null),
        ("image_id", json!("../x")),
        ("offset", json!(1)),
        ("size", json!(640)),
        ("request_id", Value::Null),
        ("v", json!(6)),
    ] {
        let mut v = good.clone();
        v[key] = value;
        assert!(parse(&serde_json::to_vec(&v).unwrap()).unwrap().is_err());
    }
    assert!(parse(b"{\"v\":7,\"command\":\"status\"}").is_none());
    assert!(parse(&vec![b' '; 512]).is_none());
}
#[test]
fn cancellation_shape_is_fixed_and_never_accepts_image_fields() {
    let mut v = json!({"v":7,"command":"art_cancel","instance_id":"a".repeat(32),"generation":7,"art_epoch":1,"request_id":1});
    assert!(parse(&serde_json::to_vec(&v).unwrap()).unwrap().is_ok());
    v["image_id"] = json!("b".repeat(32));
    assert!(parse(&serde_json::to_vec(&v).unwrap()).unwrap().is_err());
}
#[test]
fn only_exact_spotify_template_is_allowed() {
    assert_eq!(
        image_url(None, &[1; 20]).unwrap(),
        format!("https://i.scdn.co/image/{}", "01".repeat(20))
    );
    for value in [
        "http://i.scdn.co/image/{file_id}",
        "https://i.scdn.co.evil.test/image/{file_id}",
        "https://i.scdn.co/image/{file_id}?x=1",
        "https://user@i.scdn.co/image/{file_id}",
        "https://i.scdn.co:443/image/{file_id}",
    ] {
        assert!(image_url(Some(value), &[1; 20]).is_err());
    }
}
#[test]
fn cdn_request_carries_no_credentials_or_provider_query() {
    let request = image_request(
        None,
        Key {
            file: [1; 20],
            size: 64,
        },
    )
    .unwrap();
    assert_eq!(request.method(), "GET");
    assert_eq!(request.uri().host(), Some("i.scdn.co"));
    assert!(request.uri().query().is_none());
    assert!(request.headers().get("authorization").is_none());
    assert!(request.headers().get("client-token").is_none());
    assert!(request.headers().get("cookie").is_none());
    assert_eq!(request.headers().len(), 2);
    assert!(request.body().is_empty());
}
#[test]
fn png_dimensions_are_checked_before_decoder_admission() {
    assert!(check_image(&png(64), 64, "image/png").is_ok());
    assert!(check_image(&png(300), 300, "image/png").is_ok());
    for side in [0, 42, 148, 640, 65536] {
        assert!(check_image(&png(side), 64, "image/png").is_err());
    }
    for length in 0..33 {
        assert!(dimensions(&png(64)[..length]).is_none());
    }
}
#[test]
fn baseline_and_progressive_jpeg_headers_have_exact_size() {
    for marker in [0xc0, 0xc1, 0xc2] {
        assert!(check_image(&jpeg(64, marker), 64, "image/jpeg").is_ok());
        assert!(check_image(&jpeg(300, marker), 300, "image/jpeg").is_ok());
    }
    assert!(check_image(&jpeg(640, 0xc2), 300, "image/jpeg").is_err());
    assert!(dimensions(&[0xff, 0xd8, 0xff, 0xe0, 0, 1]).is_none());
    assert!(dimensions(&[0xff, 0xd8, 0xff, 0xda, 0, 8, 0, 0, 0, 0, 0, 0]).is_none());
}
#[test]
fn body_size_mime_and_signature_are_independent_gates() {
    assert!(check_image(&png(64), 64, "image/jpeg").is_err());
    assert!(check_image(&jpeg(64, 0xc0), 64, "text/html").is_err());
    let mut p = png(64);
    p.resize(32769, 0);
    assert_eq!(check_image(&p, 64, "image/png"), Err("art_limit"));
    assert!(check_image(&[], 300, "image/png").is_err());
    assert!(check_image(&png(64), 42, "image/png").is_err());
}
#[test]
fn manifest_is_opaque_deduplicated_and_bounded() {
    let mut e = Engine::new(true);
    let v = e.manifest(7, &[pair(); crate::catalog::ROWS+1], pair(), 0, false, false);
    assert_eq!(v["rows"].as_array().unwrap().len(), crate::catalog::ROWS);
    assert_eq!(e.refs.len(), 1);
    let id = v["rows"][0]["image_id"].as_str().unwrap();
    assert!(hex32(id));
    assert_ne!(id, "01".repeat(16));
    assert_eq!(v["context"]["image_id"], id);
    let same = e.manifest(7, &[pair()], pair(), 0, false, false);
    assert_eq!(same["rows"][0]["image_id"], id);
    let empty = e.manifest(8, &[], ImagePair::default(), 0, false, false);
    assert!(empty["rows"].as_array().unwrap().is_empty());
    assert!(e.refs.is_empty());
}
#[test]
fn now_art_binds_to_selected_playback_generation_and_retires() {
    let mut e = Engine::new(true);
    e.selected(pair(), 10);
    assert!(e.manifest(7, &[], ImagePair::default(), 10, true, false)["now"].is_null());
    let now = e.manifest(7, &[], ImagePair::default(), 11, true, false);
    assert_eq!(now["now"]["playback_generation"], 11);
    assert!(!e.manifest(8, &[], ImagePair::default(), 11, true, false)["now"].is_null());
    assert!(e.manifest(8, &[], ImagePair::default(), 11, false, false)["now"].is_null());
    assert!(e.selected.is_none());
}
#[test]
fn cached_byte_chunks_fit_legacy_socket_and_bind_request() {
    let (mut e, id) = engine();
    let bytes = Bytes::from(vec![7; 4000]);
    e.cache.push_back(Cached {
        key: Key {
            file: [1; 20],
            size: 64,
        },
        body: bytes,
    });
    let first = e.request(&req(&id, 64, 0, 0, e.epoch()), None).unwrap();
    let encoded = envelope(7, Ok(first)).encode().unwrap();
    let response: Value = serde_json::from_slice(&encoded).unwrap();
    let first = &response["art"];
    let request_id = first["request_id"].as_u64().unwrap();
    assert_eq!(first["eof"], false);
    assert_eq!(first["data_b64"].as_str().unwrap().len(), 4096);
    assert!(encoded.len() < 8191);
    assert_eq!(
        e.request(&req(&id, 64, 3072, request_id + 1, e.epoch()), None)
            .err(),
        Some("stale_art")
    );
    let last = e
        .request(&req(&id, 64, 3072, request_id, e.epoch()), None)
        .unwrap();
    let last = serde_json::to_value(last).unwrap();
    assert_eq!(last["total_bytes"], 4000);
    assert_eq!(last["eof"], true);
    assert!(e.transfer.is_none());
}
#[test]
fn stale_epoch_generation_unknown_handle_and_disabled_requests_refuse() {
    let (mut e, id) = engine();
    let mut r = req(&id, 64, 0, 0, e.epoch() + 1);
    assert_eq!(e.request(&r, None).err(), Some("stale_art"));
    r.art_epoch = e.epoch();
    r.generation = 6;
    assert_eq!(e.request(&r, None).err(), Some("stale_catalog"));
    assert_eq!(
        e.request(&req(&"b".repeat(32), 64, 0, 0, e.epoch()), None)
            .err(),
        Some("art_unavailable")
    );
    e.enabled = false;
    assert_eq!(
        e.request(&req(&id, 64, 0, 0, e.epoch()), None).err(),
        Some("art_unavailable")
    );
}
#[test]
fn cache_reserves_download_capacity_and_evicts_oldest() {
    let mut e = Engine::new(true);
    for byte in 1..=4 {
        e.cache.push_back(Cached {
            key: Key {
                file: [byte; 20],
                size: 300,
            },
            body: Bytes::from(vec![0; 98304]),
        });
    }
    assert_eq!(e.cached_bytes(), CACHE_LIMIT);
    e.reserve(98304).unwrap();
    assert_eq!(e.cached_bytes() + 98304, CACHE_LIMIT);
    assert_eq!(e.cache.front().unwrap().key.file, [2; 20]);
    assert!(e.reserve(CACHE_LIMIT + 1).is_err());
    e.reset();
    assert_eq!(e.cached_bytes(), 0);
    assert!(e.refs.is_empty());
}
#[test]
fn active_transfer_excludes_other_images_and_cancel_is_bound() {
    let (mut e, id) = engine();
    e.cache.push_back(Cached {
        key: Key {
            file: [1; 20],
            size: 64,
        },
        body: Bytes::from(vec![0; 4000]),
    });
    e.request(&req(&id, 64, 0, 0, e.epoch()), None).unwrap();
    assert_eq!(
        e.request(&req(&id, 300, 0, 0, e.epoch()), None).err(),
        Some("busy")
    );
    let mut cancel = req(&id, 64, 0, 0, e.epoch());
    cancel.command = Command::ArtCancel;
    cancel.image_id = None;
    cancel.size = None;
    cancel.offset = None;
    cancel.request_id = 99;
    assert_eq!(e.request(&cancel, None).err(), Some("stale_art"));
    cancel.request_id = e.transfer.as_ref().unwrap().id;
    assert!(e.request(&cancel, None).is_ok());
    assert!(e.transfer.is_none());
}
#[test]
fn cancellation_retains_worker_until_join_and_never_spawns_a_replacement() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (mut e, id) = engine();
            let task = tokio::spawn(std::future::pending::<ArtResult<Bytes>>());
            e.download = Some(Download {
                transfer: 1,
                epoch: e.epoch(),
                generation: 7,
                task,
            });
            e.cancel();
            assert!(e.download.is_some());
            assert_eq!(
                e.request(&req(&id, 64, 0, 0, e.epoch()), None).err(),
                Some("busy")
            );
            let task = e.take_shutdown().unwrap();
            assert!(task.await.unwrap_err().is_cancelled());
            assert!(e.download.is_none());
        });
}
#[test]
fn late_completion_after_navigation_is_reaped_without_publication() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (mut e, id) = engine();
            e.transfer = Some(Transfer {
                id: 1,
                key: Key {
                    file: [1; 20],
                    size: 64,
                },
                handle: id,
                body: None,
                error: None,
                touched: Instant::now(),
            });
            e.download = Some(Download {
                transfer: 1,
                epoch: e.epoch(),
                generation: 7,
                task: tokio::spawn(async { Ok(Bytes::from_static(b"discard")) }),
            });
            tokio::task::yield_now().await;
            e.navigate(8);
            e.reap();
            assert!(e.download.is_none());
            assert!(e.transfer.is_none());
            assert!(e.cache.is_empty());
        });
}
#[test]
fn expired_transfer_and_counter_overflow_remain_bounded() {
    let (mut e, id) = engine();
    e.cache.push_back(Cached {
        key: Key {
            file: [1; 20],
            size: 64,
        },
        body: Bytes::from(vec![0; 4000]),
    });
    e.request(&req(&id, 64, 0, 0, e.epoch()), None).unwrap();
    e.transfer.as_mut().unwrap().touched = Instant::now() - Duration::from_secs(11);
    let old = e.transfer.as_ref().unwrap().id;
    assert_eq!(
        e.request(&req(&id, 64, 3072, old, e.epoch()), None).err(),
        Some("stale_art")
    );
    e.next = u64::MAX;
    assert_eq!(
        e.request(&req(&id, 64, 0, 0, e.epoch()), None).err(),
        Some("art_limit")
    );
    e.epoch = u64::MAX;
    e.reset();
    assert!(!e.enabled);
}

#[test]
fn v8_manifest_holds_twenty_distinct_rows_plus_context_and_now() {
    let mut e=Engine::new(true);let rows=(1..=crate::catalog::ROWS).map(|n|ImagePair{small:Some([n as u8;20]),default:None}).collect::<Vec<_>>();
    // Select binds on the first newer active playback generation.
    let now=ImagePair{small:Some([22;20]),default:None};let context=ImagePair{small:Some([21;20]),default:None};
    e.selected(now,10);let manifest=e.manifest(7,&rows,context,11,true,false);
    assert_eq!(manifest["rows"].as_array().unwrap().len(),20);assert!(!manifest["context"].is_null());assert!(!manifest["now"].is_null());
    assert_eq!(e.refs.len(),22);
}

#[tokio::test]
async fn tiny_covers_cannot_grow_cache_metadata_indefinitely() {
    let mut e = Engine::new(true);
    for number in 1..=512_u64 {
        let mut file = [0; 20];
        file[..8].copy_from_slice(&number.to_be_bytes());
        let key = Key { file, size: 64 };
        e.reserve(cap(key.size).unwrap()).unwrap();
        e.transfer = Some(Transfer {
            id: number, key, handle: "fixture".into(), body: None,
            error: None, touched: Instant::now(),
        });
        e.download = Some(Download {
            transfer: number, epoch: e.epoch(), generation: e.generation,
            task: tokio::spawn(async { Ok(Bytes::from(png(64))) }),
        });
        tokio::task::yield_now().await;
        e.reap();
        assert!(e.download.is_none());
        assert!(e.transfer.take().unwrap().body.is_some());
    }
    println!("tiny entries {}", e.cache.len());
    assert_eq!(e.cache.len(), 128);
    assert_eq!(e.cache.front().unwrap().key.file[..8], 385_u64.to_be_bytes());
    assert_eq!(e.cache.back().unwrap().key.file[..8], 512_u64.to_be_bytes());
    e.reset();
    assert_eq!(e.cached_bytes(), 0);
}

#[cfg(feature = "offline-native-catalog-test")]
#[tokio::test(start_paused = true)]
async fn artwork_throttle_covers_other_images_and_expires() {
    use librespot_core::{config::SessionConfig, http_client::offline_http::{Reply, Script, Step}};
    let mut image = Reply::ok(Bytes::from(png(64)));
    image.headers.insert("content-type", "image/png".parse().unwrap());
    let steps = [Reply::response(hyper::StatusCode::TOO_MANY_REQUESTS, vec![]), image]
        .into_iter()
        .map(|reply| Step {
            origin: "https://i.scdn.co".parse().unwrap(),
            check: |request| request.method() == "GET" && request.uri().path().starts_with("/image/"),
            reply,
        })
        .collect();
    let (script, mut control) = Script::new(steps).unwrap();
    let session = Session::new_offline_http(SessionConfig::default(), script).unwrap();
    let image = |n| Key { file: [n; 20], size: 64 };
    assert_eq!(fetch(session.clone(), image(1)).await.unwrap_err(), "art_unavailable");
    tokio::time::advance(Duration::from_millis(999)).await;
    assert_eq!(fetch(session.clone(), image(2)).await.unwrap_err(), "art_unavailable");
    tokio::time::advance(Duration::from_millis(1)).await;
    assert_eq!(fetch(session.clone(), image(2)).await.unwrap(), png(64));
    session.shutdown();
    control.finish().await.unwrap();
}

#[test]
fn full_cover_replies_share_bytes_and_keep_the_v7_and_v8_envelopes() {
    for version in [7, 8] {
        let (mut e, id) = engine();
        let body = Bytes::from((0..98304).map(|i| i as u8).collect::<Vec<_>>());
        e.cache.push_back(Cached {
            key: Key { file: [2; 20], size: 300 },
            body: body.clone(),
        });
        e.next = u64::MAX - 1;
        for offset in (0..body.len()).step_by(CHUNK) {
            let token = if offset == 0 { 0 } else { u64::MAX };
            let mut request = req(&id, 300, offset as u32, token, e.epoch());
            request.v = version;
            let reply = e.request(&request, None).unwrap();
            let Art::Ready { data_b64, .. } = &reply else { panic!("expected cached data") };
            let chunk = &body[offset..offset + CHUNK];
            assert_eq!(data_b64.as_ptr(), chunk.as_ptr());
            let encoded = envelope(version, Ok(reply)).encode().unwrap();
            assert!(encoded.len() < 8191);
            assert_eq!(serde_json::from_slice::<Value>(&encoded).unwrap(), json!({
                "v":version,"ok":true,"accepted":false,"error":null,
                "art":{"state":"ready","request_id":u64::MAX,"image_id":id,"size":300,
                    "total_bytes":body.len(),"offset":offset,"data_b64":openssl::base64::encode_block(chunk),
                    "eof":offset + CHUNK == body.len()}
            }));
        }
        assert!(e.transfer.is_none());
        for (art, expected) in [
            (Art::Pending { request_id: 4 }, json!({"state":"pending","request_id":4})),
            (Art::Unavailable, json!({"state":"unavailable"})),
        ] {
            let encoded = envelope(version, Ok(art)).encode().unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&encoded).unwrap(), json!({
                "v":version,"ok":true,"accepted":false,"error":null,"art":expected
            }));
        }
    }
}
