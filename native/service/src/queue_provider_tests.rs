use super::*;
fn uri(n:u64)->String{format!("spotify:track:{n:022}")}
fn raw(tracks:Vec<Value>)->Vec<u8>{serde_json::to_vec(&json!({"pages":[{"tracks":tracks}]})).unwrap()}
#[test]
fn spotify_queue_radio_generated_context_preserves_occurrences(){let pages=context(&raw(vec![json!({"uri":uri(1)}),json!({"uri":uri(1)})])).ok().unwrap();assert_eq!(pages[0].tracks.len(),2);}
#[test]
fn spotify_queue_radio_missing_pages_and_loading_refuse(){for body in [b"{}".as_slice(),br#"{"loading":true,"pages":[]}"#]{assert!(context(body).is_err());}assert!(context(br#"{"pages":[]}"#).is_ok());}
#[test]
fn spotify_queue_radio_external_and_traversal_links_refuse(){for link in ["https://evil.invalid/x","//evil/x","/a/../b","/a/%2e%2e/b","hm://evil/../b"]{let body=serde_json::to_vec(&json!({"tracks":[],"nextPageUrl":link})).unwrap();assert!(continuation(&body).is_err());}}
#[test]
fn spotify_queue_radio_gid_mismatch_refuses(){let body=raw(vec![json!({"uri":uri(1),"gid":"AAAAAAAAAAAAAAAAAAAAAA=="})]);assert!(context(&body).is_err());}
#[test]
fn spotify_queue_radio_body_page_and_track_bounds(){assert!(context(&vec![b' ';MAX_BODY+1]).is_err());let body=serde_json::to_vec(&json!({"pages":(0..9).map(|_|json!({"tracks":[]})).collect::<Vec<_>>()})).unwrap();assert!(context(&body).is_err());let body=raw((0..257).map(|_|json!({"uri":uri(1)})).collect());assert!(context(&body).is_err());}
#[test]
fn spotify_queue_radio_only_typed_tracks_enter_queue(){let pages=context(&raw(vec![json!({"uri":"spotify:episode:0000000000000000000001"}),json!({"uri":uri(1)})])).ok().unwrap();assert_eq!(pages[0].tracks.len(),1);assert!(context(&raw(vec![json!({"uri":"spotify:track:bad"})])).is_err());}

fn full_queue_cache() -> QueueContext {
    let rows = (1..=53).map(|i| CatalogRow {
        uri: uri(i), title: "T".repeat(96), artist: "A".repeat(64),
        art: Default::default(), duration_ms: Some(240_000),
    }).collect();
    QueueContext::liked(None, rows)
}

#[test]
#[ignore = "host microbenchmark; run explicitly with --ignored --nocapture"]
fn queue_metadata_snapshot_cost() {
    let context = full_queue_cache();
    let start = std::time::Instant::now();
    for _ in 0..10_000 {
        std::hint::black_box(context.clone());
    }
    eprintln!("10000 queue metadata snapshots (53 rows): {:?}", start.elapsed());
}

#[test]
fn queue_snapshots_share_metadata_until_eviction() {
    let context = full_queue_cache();
    let mut next = context.clone();
    assert_eq!(context.cache.as_ptr(), next.cache.as_ptr());
    let first = uri(1);
    next.retain(|_| true);
    assert_eq!(context.cache.as_ptr(), next.cache.as_ptr());
    next.retain(|uri| uri == first);
    assert_eq!(next.cache.len(), 1);
    assert!(next.row(&first).is_some() && next.row(&uri(2)).is_none());
    assert_eq!(context.cache.len(), 53);
    assert!(context.row(&uri(2)).is_some());
}

#[test]
fn queue_eviction_keeps_surviving_metadata_shared() {
    let context = full_queue_cache();
    let mut next = context.clone();
    let first = uri(1);
    next.retain(|id| id != first);
    assert_eq!(next.cache.len(), 52);
    assert_eq!(context.cache.len(), 53);
    assert_eq!(next.cache[0].uri, context.cache[1].uri);
    assert_eq!(next.cache[0].title.as_ptr(), context.cache[1].title.as_ptr());
    assert!(context.row(&first).is_some() && next.row(&first).is_none());
}

#[test]
fn queue_radio_snapshots_share_unread_pages() {
    let mut context = full_queue_cache();
    let mut cursor = Radio::new(uri(1));
    cursor.pages.push_back(RadioPage {
        tracks: (2..=237).map(uri).collect(), page: None, next: None,
    });
    context.source = Source::Radio(Arc::new(cursor));
    let mut staged = context.clone();
    let (Source::Radio(original), Source::Radio(snapshot)) = (&context.source, &mut staged.source)
        else { panic!("expected radio") };
    assert!(Arc::ptr_eq(original, snapshot));
    let next = Arc::make_mut(snapshot);
    assert_eq!(next.pages[0].tracks.pop_front(), Some(uri(2)));
    next.visited.push_back("p1".into());
    assert_eq!(next.pages[0].tracks[0], uri(3));
    assert!(original.visited.is_empty());
    assert_eq!(original.pages[0].tracks[0], uri(2));
}
