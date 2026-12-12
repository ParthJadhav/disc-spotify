use super::*;
use serde_json::json;
fn uri(kind: &str, n: u128) -> String {
    format!(
        "spotify:{kind}:{}",
        SpotifyId { id: n }.to_base62().unwrap()
    )
}
fn fixture<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|_| panic!("discovery fixture failed"))
}
// one searchDesktop hit in pathfinder's shape (a track sits one level deeper)
fn hit(kind: &str, uri: String, name: &str) -> serde_json::Value {
    match kind {
        "track" => json!({"item":{"__typename":"TrackResponseWrapper","data":{"__typename":"Track","uri":uri,"name":name,
            "artists":{"items":[{"profile":{"name":"Artist"}}]}}}}),
        "artist" => json!({"__typename":"ArtistResponseWrapper","data":{"__typename":"Artist","uri":uri,"profile":{"name":name}}}),
        "playlist" => json!({"__typename":"PlaylistResponseWrapper","data":{"__typename":"Playlist","uri":uri,"name":name,
            "ownerV2":{"data":{"name":"Owner"}}}}),
        _ => json!({"__typename":"AlbumResponseWrapper","data":{"__typename":"Album","uri":uri,"name":name,
            "artists":{"items":[{"profile":{"name":"Artist"}}]}}}),
    }
}
fn section_key(kind: &str) -> &'static str {
    match kind { "track" => "tracksV2", "artist" => "artists", "album" => "albumsV2", _ => "playlists" }
}
fn pathfinder(sections: Vec<(&str, Vec<serde_json::Value>)>) -> Vec<u8> {
    let mut v2 = serde_json::Map::new();
    for (kind, items) in sections {
        v2.insert(section_key(kind).into(), json!({"totalCount":items.len(),"items":items}));
    }
    serde_json::to_vec(&json!({"data":{"searchV2":v2}})).unwrap()
}
fn search() -> Browser {
    let (mut b, _) = fixture(prepare("synthetic", Action::Search("Doors".into()), None));
    b.current.sections = fixture(search_sections(&pathfinder(vec![
        ("track", vec![hit("track", uri("track", 1), "Track")]),
        ("artist", vec![hit("artist", uri("artist", 2), "Artist")]),
        ("album", vec![hit("album", uri("album", 3), "Album")]),
        ("playlist", vec![hit("playlist", uri("playlist", 4), "Playlist")]),
    ])));
    b.current.rows = section_rows(&b.current.sections);
    b.current.next.terminal = true;
    b
}
fn open(b: &Browser, index: u8) -> Browser {
    fixture(prepare("synthetic", Action::Open(index), Some(b))).0
}
#[test]
fn v82_search_categories_open_track_artist_album_playlist_and_back() {
    let root = search();
    assert_eq!(root.view().view, "search");
    assert_eq!(root.view().entries.len(), 4);
    assert!(root.tracks().is_empty());
    for (i, kind) in [
        (0, Kind::Tracks),
        (1, Kind::Artists),
        (2, Kind::Albums),
        (3, Kind::Playlists),
    ] {
        let mut category = open(&root, i);
        assert_eq!(category.current.kind, kind);
        assert!(category.view().can_back);
        // Static category windows are paged locally; native load additionally hydrates track identities.
        category.current.rows = category.current.inline.as_ref().unwrap().to_vec();
        category.current.next.terminal = true;
        if i > 0 {
            let entity = open(&category, 0);
            assert_eq!(
                entity.current.kind,
                match i {
                    1 => Kind::Artist,
                    2 => Kind::Album,
                    _ => Kind::Playlist,
                }
            );
            let (back, load) = fixture(prepare("synthetic", Action::Back, Some(&entity)));
            assert!(!load);
            assert_eq!(back.current.rows[0].uri, category.current.rows[0].uri);
        } else {
            assert_eq!(category.tracks()[0].uri, uri("track", 1));
        }
        let (back, load) = fixture(prepare("synthetic", Action::Back, Some(&category)));
        assert!(!load);
        assert_eq!(
            serde_json::to_value(back.view()).unwrap(),
            serde_json::to_value(root.view()).unwrap()
        );
    }
}
#[test]
fn v82_artist_market_tracks_and_albums_nested_back_and_limits() {
    use librespot_protocol::metadata::{AlbumGroup, TopTracks, Track};
    let artist = Artist {
        name: Some("Artist".into()),
        top_track: vec![TopTracks {
            country: Some("IN".into()),
            track: vec![Track {
                gid: Some(SpotifyId { id: 5 }.to_raw().to_vec()),
                ..Default::default()
            }],
            ..Default::default()
        }],
        album_group: vec![AlbumGroup {
            album: vec![Album {
                gid: Some(SpotifyId { id: 6 }.to_raw().to_vec()),
                name: Some("Album".into()),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    let category = open(&search(), 1);
    let mut category = category;
    category.current.rows = category.current.inline.as_ref().unwrap().to_vec();
    let mut page = open(&category, 0);
    page.current.sections = fixture(artist_sections(&artist, "IN"));
    page.current.rows = section_rows(&page.current.sections);
    page.current.next.terminal = true;
    assert_eq!(page.view().view, "artist");
    assert_eq!(page.view().entries[0].kind, "tracks");
    assert_eq!(page.current.sections[0].1[0].uri, uri("track", 5));
    assert!(fixture(artist_sections(&artist, "US"))[0].1.is_empty());
    let mut albums = open(&page, 1);
    albums.current.rows = albums.current.inline.as_ref().unwrap().to_vec();
    let context = open(&albums, 0);
    assert_eq!(context.current.kind, Kind::Album);
    assert_eq!(context.parents.len(), 4);
    let mut back = context;
    for expected in ["albums", "artist", "artists", "search"] {
        let (parent, load) = fixture(prepare("synthetic", Action::Back, Some(&back)));
        assert!(!load);
        back = parent;
        assert_eq!(back.view().view, expected);
    }
    assert!(prepare("synthetic", Action::Back, Some(&back)).is_err());
    let mut too_many = artist.clone();
    too_many.top_track[0]
        .track
        .resize(ALBUM_TRACKS + 1, artist.top_track[0].track[0].clone());
    assert_eq!(fixture(artist_sections(&too_many,"IN"))[0].1.len(),ALBUM_TRACKS);
    let mut too_many = artist.clone();
    too_many.album_group[0].album = (1..=ALBUM_TRACKS + 1)
        .map(|n| Album {
            gid: Some(SpotifyId { id: n as u128 }.to_raw().to_vec()),
            ..Default::default()
        })
        .collect();
    assert_eq!(fixture(artist_sections(&too_many,"IN"))[1].1.len(),ALBUM_TRACKS);
}
#[test]
fn v82_discovery_provider_limits_identity_text_and_body() {
    assert!(search_sections(&vec![b' '; SEARCH_BODY + 1]).is_err());
    assert!(search_sections(b"{}").is_err());
    for kind in ["track", "artist", "album", "playlist"] {
        let one = hit(kind, uri(kind, 1), &"\\".repeat(1000));
        let parsed = fixture(search_sections(&pathfinder(vec![(kind, vec![one.clone(); ROWS])])));
        let rows = &parsed.iter().find(|(_, r)| !r.is_empty()).unwrap().1;
        assert_eq!(rows[0].title.len(), 128);
        assert_eq!(rows.len(), 1, "duplicates collapse");
        assert!(search_sections(&pathfinder(vec![(kind, vec![one; ROWS + 1])])).is_err());
        // a malformed or restricted hit is skipped, never the whole search
        let mut restricted = hit(kind, uri(kind, 2), "Hidden");
        let data = if kind == "track" { restricted.pointer_mut("/item/data") } else { restricted.pointer_mut("/data") }.unwrap();
        data["__typename"] = json!("RestrictedContent");
        let parsed = fixture(search_sections(&pathfinder(vec![(kind, vec![
            hit(kind, "spotify:bogus:1".into(), "bad"), json!({"nothing":true}), restricted, hit(kind, uri(kind, 3), "Good")])])));
        let rows = &parsed.iter().find(|(_, r)| !r.is_empty()).unwrap().1;
        assert!(rows.len() == 1 && rows[0].title == "Good");
    }
    // a section Spotify could not serve comes back null: the others still list
    let mut partial: serde_json::Value = serde_json::from_slice(&pathfinder(vec![("track", vec![hit("track", uri("track", 1), "T")])])).unwrap();
    partial["data"]["searchV2"]["artists"] = serde_json::Value::Null;
    assert_eq!(fixture(search_sections(&serde_json::to_vec(&partial).unwrap()))[0].1.len(), 1);
    assert!(persisted_query_missing(br#"{"errors":[{"message":"PersistedQueryNotFound"}]}"#));
    assert!(!persisted_query_missing(&pathfinder(vec![])));
    let root = search();
    assert!(prepare("other", Action::Open(0), Some(&root)).is_err());
    assert!(prepare("synthetic", Action::Open(4), Some(&root)).is_err());
    let mut deep = root.clone();
    deep.parents = vec![root.current.clone(); 5];
    assert!(prepare("synthetic", Action::Open(0), Some(&deep)).is_err());
    let b = search();
    let bytes = serde_json::to_vec(&b.view()).unwrap();
    assert!(!String::from_utf8(bytes).unwrap().contains("spotify:"));
}
#[test]
fn v82_recent_snapshot_is_bounded_openable_and_preserves_back() {
    let rows = (1..=32)
        .map(|n| CatalogRow {
            uri: uri("track", n),
            title: format!("Track {n}"),
            artist: "Artist".into(),
            art: Default::default(),
            duration_ms: None,
        })
        .collect::<Vec<_>>();
    let b = fixture(Browser::recent("synthetic", &rows));
    assert_eq!(b.view().view, "recent");
    assert_eq!(b.view().entries.len(), 20);
    assert!(b.has_more());
    assert_eq!(b.view().entries[0].kind, "track");
    let child = open(&b, 0);
    assert_eq!(child.current.inline.as_ref().unwrap()[0].uri, rows[0].uri);
    let (back, load) = fixture(prepare("synthetic", Action::Back, Some(&child)));
    assert!(!load);
    assert_eq!(back.view().entries.len(), 20);
    let (next, _) = fixture(prepare("synthetic", Action::Next, Some(&b)));
    assert_eq!(next.current.history[1].offset, 20);
    assert!(Browser::recent("synthetic", &[rows.clone(), rows].concat()).is_err());
    let empty = fixture(Browser::recent("synthetic", &[]));
    assert!(!empty.has_more());
    assert!(empty.view().entries.is_empty());
}

#[test]
fn v82_artist_extended_metadata_requires_matching_kind_uri_gid_and_type() {
    use librespot_protocol::{
        entity_extension_data::{EntityExtensionData, EntityExtensionDataHeader},
        extended_metadata::{EntityExtensionDataArray, EntityExtensionDataArrayHeader},
    };
    use protobuf::{MessageField, well_known_types::any::Any};
    let target = uri("artist", 1);
    let artist = Artist {
        gid: Some(SpotifyId { id: 1 }.to_raw().to_vec()),
        ..Default::default()
    };
    let value = BatchedExtensionResponse {
        extended_metadata: vec![EntityExtensionDataArray {
            extension_kind: EnumOrUnknown::new(ExtensionKind::ARTIST_V4),
            header: MessageField::some(EntityExtensionDataArrayHeader {
                provider_error_status: 200,
                ..Default::default()
            }),
            extension_data: vec![EntityExtensionData {
                entity_uri: target.clone(),
                header: MessageField::some(EntityExtensionDataHeader {
                    status_code: 200,
                    ..Default::default()
                }),
                extension_data: MessageField::some(Any {
                    type_url: format!("type.googleapis.com/{}", Artist::descriptor().full_name()),
                    value: artist.write_to_bytes().unwrap(),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(artist_metadata(&value.write_to_bytes().unwrap(), &target).is_ok());
    assert!(artist_metadata(&value.write_to_bytes().unwrap(), &uri("artist", 2)).is_err());
    for change in 0..5 {
        let mut bad = value.clone();
        let array = &mut bad.extended_metadata[0];
        match change {
            0 => array.extension_kind = EnumOrUnknown::new(ExtensionKind::ALBUM_V4),
            1 => array.header.as_mut().unwrap().provider_error_status = 403,
            2 => array.extension_data[0].header.as_mut().unwrap().status_code = 404,
            3 => {
                array.extension_data[0]
                    .extension_data
                    .as_mut()
                    .unwrap()
                    .type_url = "wrong".into()
            }
            _ => {
                array.extension_data[0]
                    .extension_data
                    .as_mut()
                    .unwrap()
                    .value = Artist {
                    gid: Some(SpotifyId { id: 2 }.to_raw().to_vec()),
                    ..Default::default()
                }
                .write_to_bytes()
                .unwrap()
            }
        }
        assert!(artist_metadata(&bad.write_to_bytes().unwrap(), &target).is_err());
    }
}
#[test]
fn v82_search_body_carries_the_query_as_data_only() {
    let body: serde_json::Value = serde_json::from_slice(&fixture(search_body("a/b?c&\"}🙂", SEARCH_HASHES[0]))).unwrap();
    assert_eq!(body["variables"]["searchTerm"], "a/b?c&\"}🙂");
    assert_eq!(body["variables"]["limit"], ROWS);
    assert_eq!(body["operationName"], "searchDesktop");
    assert_eq!(body["extensions"]["persistedQuery"]["sha256Hash"], SEARCH_HASHES[0]);
}

#[test]
fn typed_search_skips_large_unused_fields_and_wrong_optional_shapes() {
    let mut row=hit("track",uri("track",4),"Kept");
    row["item"]["data"]["images"]=json!([{"unused":"x".repeat(30_000)}]);
    row["item"]["data"]["artists"]=json!({"items":[{"profile":false}]});
    let body=pathfinder(vec![("track",vec![json!(false),json!({"item":[]}),row])]);
    let parsed=fixture(search_sections(&body));
    assert_eq!(parsed[0].1.len(),1);assert_eq!(parsed[0].1[0].title,"Kept");assert_eq!(parsed[0].1[0].artist,"");
}

#[test]
fn search_contract_body_limit_includes_ignored_presentation_data() {
    assert_eq!(SEARCH_BODY,512*1024);
    let mut row=hit("track",uri("track",1),"Kept");
    row["item"]["data"]["images"]=json!("x".repeat(SEARCH_BODY));
    assert!(search_sections(&pathfinder(vec![("track",vec![row])])).is_err());
}

#[test]
fn search_nested_artists_and_errors_are_bounded_during_deserialization() {
    for count in [ROWS,ROWS+1,10_000] {
        let artists=serde_json::json!({"items":vec![serde_json::json!({});count]});
        let errors=serde_json::json!({"errors":vec![serde_json::json!({});count]});
        let artists=serde_json::from_slice::<SearchArtists>(&serde_json::to_vec(&artists).unwrap());
        let errors=serde_json::from_slice::<SearchReply>(&serde_json::to_vec(&errors).unwrap());
        assert_eq!(artists.is_ok(),count<=ROWS);
        assert_eq!(errors.is_ok(),count<=ROWS);
    }
    for value in ["null","false","{}","42"] {
        let body=format!("{{\"errors\":{value}}}");
        assert!(serde_json::from_str::<SearchReply>(&body).is_ok());
        let body=format!("{{\"items\":{value}}}");
        assert!(serde_json::from_str::<SearchArtists>(&body).is_ok());
    }
}

#[test]
fn search_categories_reject_the_twenty_first_item_during_deserialization() {
    for count in [21,100_000] {
        let body=pathfinder(vec![("track",vec![json!({});count])]);
        assert!(body.len()<SEARCH_BODY);
        let error=serde_json::from_slice::<SearchReply>(&body).err().unwrap().to_string();
        assert!(error.contains("search item limit"));
    }
}

#[test]
fn navigation_shares_section_storage_and_isolates_visible_edits() {
    let root = search();
    let original = &root.current.sections[1].1[0];
    let mut category = open(&root, 1);
    let inline = category.current.inline.as_ref().unwrap();
    assert!(std::ptr::eq(original, &inline[0]));
    category.current.rows = inline.to_vec();
    category.current.rows[0].title.clear();
    let (restored, load) = fixture(prepare("synthetic", Action::Back, Some(&category)));
    assert!(!load);
    assert!(std::ptr::eq(original, &restored.current.sections[1].1[0]));
    assert!(!original.title.is_empty());
    assert_eq!(root.current.rows[1].title, restored.current.rows[1].title);
}
