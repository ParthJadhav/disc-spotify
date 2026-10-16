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
