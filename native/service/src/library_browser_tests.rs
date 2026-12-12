use super::*;
use librespot_protocol::{
    collection2v2::CollectionItem,
    entity_extension_data::{EntityExtensionData, EntityExtensionDataHeader},
    extended_metadata::{EntityExtensionDataArray, EntityExtensionDataArrayHeader},
    metadata::{Artist, Disc, Track},
    playlist4_external::{Item, ListAttributes, ListItems, MetaItem},
};
use protobuf::{MessageField, well_known_types::any::Any};

#[track_caller]
fn fixture_failure<T>(_: Failure) -> T {
    panic!("library browser fixture returned unexpected failure");
}

fn uri(kind: &str, n: u8) -> String {
    format!("spotify:{kind}:{n:022}")
}
fn list(uris: &[String], position: i32, total: Option<i32>, more: bool) -> SelectedListContent {
    SelectedListContent {
        length: total,
        revision: Some(vec![1]),
        contents: MessageField::some(ListItems {
            pos: Some(position),
            truncated: Some(more),
            items: uris
                .iter()
                .map(|uri| Item {
                    uri: Some(uri.clone()),
                    ..Default::default()
                })
                .collect(),
            meta_items: uris
                .iter()
                .map(|_| MetaItem {
                    attributes: MessageField::some(ListAttributes {
                        name: Some("Synthetic playlist".into()),
                        ..Default::default()
                    }),
                    status_code: Some(200),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }),
        ..Default::default()
    }
}
fn browser(kind: Kind) -> Browser {
    let mut frame = Frame::new(kind, String::new(), "Synthetic library".into());
    frame.rows = vec![Entry {
        owner: String::new(),
        art: Default::default(),
        uri: uri(
            if kind == Kind::Albums {
                "album"
            } else {
                "playlist"
            },
            1,
        ),
        title: "Synthetic context".into(),
        artist: String::new(),
        duration_ms: None,
    }];
    Browser {
        username: Zeroizing::new("synthetic".into()),
        parents: Vec::new(),
        current: frame,
    }
}
fn album_fixture(id: &str, tracks: &[String]) -> BatchedExtensionResponse {
    let album = Album {
        gid: Some(typed_id(id, "album").unwrap_or_else(fixture_failure).to_raw().to_vec()),
        name: Some("Synthetic album".into()),
        artist: vec![Artist {
            name: Some("Synthetic artist".into()),
            ..Default::default()
        }],
        disc: vec![Disc {
            number: Some(1),
            track: tracks
                .iter()
                .map(|uri| Track {
                    gid: Some(typed_id(uri, "track").unwrap_or_else(fixture_failure).to_raw().to_vec()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }],
        ..Default::default()
    };
    BatchedExtensionResponse {
        extended_metadata: vec![EntityExtensionDataArray {
            header: MessageField::some(EntityExtensionDataArrayHeader {
                provider_error_status: 200,
                ..Default::default()
            }),
            extension_kind: EnumOrUnknown::new(ExtensionKind::ALBUM_V4),
            extension_data: vec![EntityExtensionData {
                entity_uri: id.into(),
                header: MessageField::some(EntityExtensionDataHeader {
                    status_code: 200,
                    ..Default::default()
                }),
                extension_data: MessageField::some(Any {
                    type_url: format!("type.googleapis.com/{}", Album::descriptor().full_name()),
                    value: album.write_to_bytes().unwrap(),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[test]
fn canonical_uri_types_and_legacy_playlist_normalization() {
    assert_eq!(
        playlist_uri("spotify:user:synthetic:playlist:0000000000000000000001").unwrap_or_else(fixture_failure),
        Some(uri("playlist", 1))
    );
    assert!(
        playlist_uri("spotify:start-group:synthetic")
            .unwrap_or_else(fixture_failure)
            .is_none()
    );
    for value in [
        uri("album", 0),
        "spotify:album:zzzzzzzzzzzzzzzzzzzzzz".into(),
        uri("track", 1),
    ] {
        assert!(typed_id(&value, "album").is_err());
    }
}
#[test]
fn rootlist_uses_raw_folder_positions_and_preserves_duplicate_occurrences() {
    let input = [
        "spotify:start-group:synthetic".into(),
        uri("playlist", 1),
        uri("playlist", 1),
        "spotify:end-group:synthetic".into(),
        uri("playlist", 2),
    ];
    let mut cursor = Cursor::default();
    let rows = list_page(
        &list(&input, 0, Some(8), true).write_to_bytes().unwrap(),
        &mut cursor,
        true,
    )
    .unwrap_or_else(fixture_failure);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].uri, rows[1].uri);
    assert_eq!(cursor.offset, 5);
    assert!(!cursor.terminal);
    let rows = list_page(
        &list(
            &[uri("playlist", 3), uri("playlist", 4), uri("playlist", 5)],
            5,
            Some(8),
            false,
        )
        .write_to_bytes()
        .unwrap(),
        &mut cursor,
        true,
    )
    .unwrap_or_else(fixture_failure);
    assert_eq!(rows.len(), 3);
    assert_eq!(cursor.offset, 8);
    assert!(cursor.terminal);
}
#[test]
fn optional_headers_and_unaligned_decorations_do_not_invalidate_items() {
    let mut value = list(&[uri("playlist", 1)], 0, None, false);
    value.revision = None;
    value.contents.as_mut().unwrap().meta_items.clear();
    let mut cursor = Cursor::default();
    let rows = list_page(&value.write_to_bytes().unwrap(), &mut cursor, true).unwrap_or_else(fixture_failure);
    assert_eq!(rows[0].title, "Playlist");
    assert!(cursor.revision.is_none());
    assert!(cursor.terminal);
    value.contents.as_mut().unwrap().pos = None;
    assert!(
        list_page(
            &value.write_to_bytes().unwrap_or_default(),
            &mut Cursor::default(),
            true
        )
        .is_err()
    );
}
#[test]
fn wrong_page_geometry_excess_rows_and_changed_revision_are_refused() {
    let mut cursor = Cursor::default();
    let value = list(&[uri("playlist", 1)], 1, Some(2), false);
    assert!(list_page(&value.write_to_bytes().unwrap(), &mut cursor, true).is_err());
    let value = list(&vec![uri("playlist", 1); ROWS+1], 0, Some(ROWS as i32+1), false);
    assert!(list_page(&value.write_to_bytes().unwrap(), &mut cursor, true).is_err());
    let mut cursor = Cursor {
        revision: Some(vec![2]),
        ..Default::default()
    };
    let error = list_page(
        &list(&[uri("playlist", 1)], 0, Some(1), false)
            .write_to_bytes()
            .unwrap(),
        &mut cursor,
        true,
    )
    .err()
    .unwrap();
    assert_eq!(error.phase, "library_changed");
}
#[test]
fn playlist_track_occurrences_survive_metadata_deduplication() {
    let tracks = [
        uri("track", 1),
        uri("track", 1),
        "spotify:episode:synthetic".into(),
        uri("track", 2),
    ];
    let mut cursor = Cursor::default();
    let mut rows = list_page(
        &list(&tracks, 0, Some(4), false).write_to_bytes().unwrap(),
        &mut cursor,
        false,
    )
    .unwrap_or_else(fixture_failure);
    assert_eq!(rows.len(), 3);
    assert_eq!(unique(&rows), vec![uri("track", 1), uri("track", 2)]);
    hydrate_occurrences(
        &mut rows,
        vec![
            CatalogRow {
                art: Default::default(),
                uri: uri("track", 2),
                title: "Second".into(),
                artist: "B".into(),
                duration_ms: Some(200),
            },
            CatalogRow {
                art: Default::default(),
                uri: uri("track", 1),
                title: "First".into(),
                artist: "A".into(),
                duration_ms: Some(100),
            },
        ],
    )
    .unwrap_or_else(fixture_failure);
    assert_eq!(
        rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
        vec!["First", "First", "Second"]
    );
    assert_eq!(rows[1].duration_ms, Some(100));
    assert_eq!(cursor.offset, 4);
}
#[test]
fn collection_filters_live_album_records_only_and_keeps_continuation() {
    let value = PageResponse {
        items: vec![
            CollectionItem {
                uri: uri("track", 1),
                ..Default::default()
            },
            CollectionItem {
                uri: uri("album", 1),
                is_removed: true,
                ..Default::default()
            },
            CollectionItem {
                uri: uri("album", 2),
                ..Default::default()
            },
        ],
        next_page_token: "cursor-one".into(),
        sync_token: "snapshot".into(),
        ..Default::default()
    };
    let mut cursor = Cursor::default();
    let rows = collection_page(
        &value.write_to_bytes().unwrap(),
        &mut cursor,
        &HashSet::new(),
    )
    .unwrap_or_else(fixture_failure);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].uri, uri("album", 2));
    assert_eq!(cursor.token, "cursor-one");
    assert!(!cursor.terminal);
    let empty = PageResponse {
        next_page_token: "cursor-two".into(),
        sync_token: "snapshot".into(),
        ..Default::default()
    };
    assert!(
        collection_page(
            &empty.write_to_bytes().unwrap(),
            &mut cursor,
            &HashSet::new()
        )
        .unwrap_or_else(fixture_failure)
        .is_empty()
    );
    assert!(!cursor.terminal);
}
#[test]
fn collection_cursor_cycles_snapshot_changes_and_bounds_are_refused() {
    let mut cursor = Cursor {
        token: "current".into(),
        sync: "snapshot".into(),
        ..Default::default()
    };
    for value in [
        PageResponse {
            next_page_token: "current".into(),
            ..Default::default()
        },
        PageResponse {
            next_page_token: "seen".into(),
            ..Default::default()
        },
        PageResponse {
            sync_token: "changed".into(),
            ..Default::default()
        },
        PageResponse {
            items: vec![CollectionItem::default(); 51],
            ..Default::default()
        },
        PageResponse {
            next_page_token: "x".repeat(CURSOR_LIMIT + 1),
            ..Default::default()
        },
    ] {
        assert!(
            collection_page(
                &value.write_to_bytes().unwrap(),
                &mut cursor.clone(),
                &HashSet::from(["seen".into()])
            )
            .is_err()
        );
    }
    let terminal = PageResponse::default();
    assert!(
        collection_page(
            &terminal.write_to_bytes().unwrap(),
            &mut cursor,
            &HashSet::new()
        )
        .unwrap_or_else(fixture_failure)
        .is_empty()
    );
    assert!(cursor.terminal);
}
#[test]
fn album_metadata_checks_identity_type_and_keeps_ordered_duplicates() {
    let id = uri("album", 1);
    let tracks = vec![uri("track", 2), uri("track", 2), uri("track", 1)];
    let value = album_fixture(&id, &tracks);
    let albums = albums_from_metadata(&value.write_to_bytes().unwrap(), &[id.clone()]).unwrap_or_else(fixture_failure);
    assert_eq!(album_track_uris(&albums[&id]).unwrap_or_else(fixture_failure), tracks);
    assert_eq!(albums[&id].name.as_deref(), Some("Synthetic album"));
    assert!(albums_from_metadata(&value.write_to_bytes().unwrap(), &[uri("album", 2)]).is_err());
    let mut bad = value.clone();
    bad.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .unwrap()
        .type_url = "wrong".into();
    assert!(albums_from_metadata(&bad.write_to_bytes().unwrap(), &[id]).is_err());
}
#[test]
fn album_track_limit_and_changed_sequence_are_explicit_refusals() {
    let id = uri("album", 1);
    let value = album_fixture(&id, &vec![uri("track", 1); 257]);
    let albums = albums_from_metadata(&value.write_to_bytes().unwrap(), &[id.clone()]).unwrap_or_else(fixture_failure);
    assert_eq!(
        album_track_uris(&albums[&id]).err().unwrap().phase,
        "library_limit"
    );
    let mut cursor = Cursor::default();
    advance_revision(&mut cursor, Some(&vec![1; 32])).unwrap_or_else(fixture_failure);
    assert_eq!(
        advance_revision(&mut cursor, Some(&vec![2; 32]))
            .err()
            .unwrap()
            .phase,
        "library_changed"
    );
}
#[test]
fn wire_has_no_container_uris_and_cannot_select_root_as_track() {
    for kind in [Kind::Albums, Kind::Playlists] {
        let browser = browser(kind);
        let encoded = serde_json::to_string(&browser.view()).unwrap();
        assert!(!encoded.contains("spotify:"));
        assert!(browser.tracks().is_empty());
        assert_eq!(browser.view().entries.len(), 1);
    }
}
#[test]
fn opening_and_back_restore_parent_window_without_another_request() {
    let original = browser(Kind::Albums);
    let (child, load) = prepare("synthetic", Action::Open(0), Some(&original)).unwrap_or_else(fixture_failure);
    assert!(load);
    assert_eq!(child.current.kind, Kind::Album);
    assert!(child.view().can_back);
    assert!(child.view().entries.is_empty());
    let (parent, load) = prepare("synthetic", Action::Back, Some(&child)).unwrap_or_else(fixture_failure);
    assert!(!load);
    assert_eq!(parent.current.rows[0].uri, original.current.rows[0].uri);
    assert!(!parent.view().can_back);
    assert!(prepare("different", Action::Back, Some(&child)).is_err());
    assert!(prepare("synthetic", Action::Open(1), Some(&original)).is_err());
}
#[test]
fn paging_uses_checkpoints_has_finite_history_and_no_partial_parent_mutation() {
    let mut original = browser(Kind::Albums);
    original.current.next.token = "next".into();
    let (next, load) = prepare("synthetic", Action::Next, Some(&original)).unwrap_or_else(fixture_failure);
    assert!(load);
    assert_eq!(original.current.page, 0);
    assert_eq!(next.current.page, 1);
    assert_eq!(next.current.history[1].token, "next");
    let (previous, load) = prepare("synthetic", Action::Previous, Some(&next)).unwrap_or_else(fixture_failure);
    assert!(load);
    assert_eq!(previous.current.page, 0);
    original.current.page = HISTORY - 1;
    original.current.history = vec![Arc::default(); HISTORY];
    assert_eq!(
        prepare("synthetic", Action::Next, Some(&original))
            .err()
            .unwrap()
            .phase,
        "library_limit"
    );
}
#[test]
fn zero_filtered_rows_with_more_data_are_scanning_not_empty_library() {
    let mut value = browser(Kind::Albums);
    value.current.rows.clear();
    value.current.next.token = "continue".into();
    assert!(value.view().scanning && value.has_more());
    value.current.next.terminal = true;
    assert!(!value.view().scanning || !value.has_more());
    value
        .current
        .next
        .pending
        .push(Entry::bare(uri("album", 1)));
    assert!(value.has_more());
}
#[test]
fn fixed_route_geometry_and_username_encoding() {
    let url = target_url(
        "https://unit.spotify.com/",
        "synthetic/name",
        "US",
        &Target::Rootlist(5, ROWS),
    )
    .unwrap_or_else(fixture_failure);
    assert!(url.path().contains("synthetic%2Fname"));
    assert!(url.query_pairs().any(|(k, v)| k == "from" && v == "5"));
    assert!(url.query_pairs().any(|(k, v)| k == "length" && v == ROWS.to_string()));
    assert!(
        target_url(
            "http://unit.spotify.com/",
            "synthetic",
            "US",
            &Target::Collection
        )
        .is_err()
    );
    assert!(
        target_url(
            "https://unit.spotify.com/",
            "synthetic",
            "USA",
            &Target::Metadata
        )
        .is_err()
    );
}
#[test]
fn body_and_utf8_title_limits() {
    assert!(decode::<PageResponse>(&vec![0; MAX_BODY + 1]).is_err());
    let name = title(&"é".repeat(100), "Album");
    assert_eq!(name.len(), 128);
    assert_eq!(title("\n\t", "Album"), "Album");
}

#[test]
fn v8_repeat_context_restarts_current_container_at_root_without_browser_parent() {
    let mut current=browser(Kind::Album);current.current.uri=uri("album",1);
    current.current.page=7;current.current.history=vec![Arc::default();8];current.current.next.terminal=true;
    let (restart,load)=prepare("synthetic",Action::Restart,Some(&current)).unwrap_or_else(fixture_failure);
    assert!(load);assert_eq!(restart.current.page,0);assert_eq!(restart.current.history.len(),1);
    assert_eq!(restart.current.uri,current.current.uri);assert_eq!(current.current.page,7);
    assert!(prepare("different",Action::Restart,Some(&current)).is_err());
    assert!(prepare("synthetic",Action::Restart,Some(&browser(Kind::Albums))).is_err());
}

#[test]
fn v85_rootlist_owner_identity_stays_private_even_at_256_bytes() {
    let mut value = list(&[uri("playlist", 1)], 0, Some(1), false);
    value.contents.as_mut().unwrap().meta_items[0].owner_username = Some("x".repeat(256));
    let rows = list_page(&value.write_to_bytes().unwrap(), &mut Cursor::default(), true).unwrap_or_else(fixture_failure);
    assert!(rows[0].artist.is_empty());
    assert_eq!(rows[0].owner.len(), 256);
    let mut browser = browser(Kind::Playlists);
    browser.current.rows = rows;
    assert!(browser.view().entries[0].artist.is_empty());
    assert!(!serde_json::to_string(&browser.view()).unwrap().contains(&"x".repeat(256)));
}

#[test]
fn album_metadata_batch_is_bounded_at_fifty() {
    let ids=(1..=50).map(|n|uri("album",n)).collect::<Vec<_>>();
    let request=BatchedEntityRequest::parse_from_bytes(&album_request(&ids).unwrap_or_else(fixture_failure)).unwrap();
    assert_eq!(request.entity_request.len(),50);
    let mut too_many=ids;too_many.push(uri("album",51));assert!(album_request(&too_many).is_err());
}

#[test]
fn queue_cursor_omits_display_rows_and_back_history() {
    for kind in [Kind::Playlist, Kind::Album] {
        let mut source = browser(kind);
        source.current.uri = uri(if kind == Kind::Album { "album" } else { "playlist" }, 1);
        source.current.page = HISTORY - 1;
        source.current.history = vec![Arc::default(); HISTORY];
        source.current.rows = (1..=20).map(|n| Entry::bare(uri("track", n))).collect();
        source.current.next.offset = 120;
        source.current.next.revision = Some(vec![2]);
        source.parents.push(browser(Kind::Playlists).current);
        let (cursor, origin) = source.queue_snapshot().unwrap_or_else(fixture_failure);
        assert_eq!(origin, source.current.uri);
        assert!(cursor.parents.is_empty() && cursor.current.rows.is_empty());
        assert_eq!(cursor.current.history.len(), 1);
        let (next, _) = prepare("synthetic", Action::Next, Some(&cursor)).unwrap_or_else(fixture_failure);
        assert_eq!(next.current.history[next.current.page].offset, 120);
        assert_eq!(next.current.history[next.current.page].revision, Some(vec![2]));
        assert_eq!(source.current.rows.len(), ROWS);
        assert_eq!(source.current.history.len(), HISTORY);
    }
}

#[test]
fn navigation_shares_checkpoints_but_keeps_retries_independent() {
    let mut first = browser(Kind::Albums);
    first.current.next.token = "second".into();
    first.current.next.pending.push(Entry::bare(uri("album", 2)));
    let (mut second, _) = prepare("synthetic", Action::Next, Some(&first)).unwrap_or_else(fixture_failure);
    second.current.next = Cursor {
        token: "third".into(),
        pending: vec![Entry::bare(uri("album", 3))],
        ..Default::default()
    };
    let (third, _) = prepare("synthetic", Action::Next, Some(&second)).unwrap_or_else(fixture_failure);
    let (mut previous, _) = prepare("synthetic", Action::Previous, Some(&third)).unwrap_or_else(fixture_failure);
    let pending = &second.current.history[1].pending;
    assert_eq!(pending[0].uri, uri("album", 2));
    assert!(std::ptr::eq(&pending[0], &previous.current.history[1].pending[0]));
    // Dropping an unsuccessful operation must leave the original cursor intact.
    previous.current.next.token = "retry".into();
    let (retried, _) = prepare("synthetic", Action::Next, Some(&previous)).unwrap_or_else(fixture_failure);
    assert_eq!(retried.current.history.len(), 3);
    assert_eq!(retried.current.history[2].token, "retry");
    assert_eq!(third.current.history[2].token, "third");
    assert_eq!(third.current.history[2].pending[0].uri, uri("album", 3));
    assert_eq!(second.current.page, 1);
    assert_eq!(first.current.next.pending[0].uri, uri("album", 2));
}
