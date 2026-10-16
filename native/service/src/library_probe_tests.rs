use super::*;
use librespot_protocol::{
    entity_extension_data::{EntityExtensionData, EntityExtensionDataHeader},
    extended_metadata::{EntityExtensionDataArray, EntityExtensionDataArrayHeader},
    metadata::{Disc, Track},
    playlist4_external::{Item, ListAttributes, ListItems, MetaItem},
};
use protobuf::{MessageField, well_known_types::any::Any};

fn uri(kind: &str, value: u8) -> String {
    format!("spotify:{kind}:{value:022}")
}
fn list_fixture(uris: &[String], total: i32, root: bool) -> SelectedListContent {
    SelectedListContent {
        revision: Some(vec![1]),
        length: Some(total),
        contents: MessageField::some(ListItems {
            pos: Some(0),
            truncated: Some((uris.len() as i32) < total),
            items: uris
                .iter()
                .map(|u| Item {
                    uri: Some(u.clone()),
                    ..Default::default()
                })
                .collect(),
            meta_items: if root {
                uris.iter()
                    .map(|_| MetaItem {
                        attributes: MessageField::some(ListAttributes {
                            name: Some("Synthetic fixture".into()),
                            ..Default::default()
                        }),
                        status_code: Some(200),
                        ..Default::default()
                    })
                    .collect()
            } else {
                Vec::new()
            },
            ..Default::default()
        }),
        ..Default::default()
    }
}
fn album_fixture(album_uri: &str, tracks: &[String]) -> BatchedExtensionResponse {
    let album = Album {
        gid: Some(typed_id(album_uri, "album").unwrap().to_raw().to_vec()),
        disc: vec![Disc {
            number: Some(1),
            track: tracks
                .iter()
                .map(|u| Track {
                    gid: Some(typed_id(u, "track").unwrap().to_raw().to_vec()),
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
                entity_uri: album_uri.to_owned(),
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
fn typed_uris_reject_wrong_type_zero_and_overflow() {
    assert_eq!(uri("track", 1).len(), 36);
    assert_eq!(uri("album", 1).len(), 36);
    assert_eq!(uri("playlist", 1).len(), 39);
    assert!(typed_id(&uri("track", 1), "album").is_err());
    assert!(typed_id(&uri("album", 0), "album").is_err());
    assert!(typed_id("spotify:album:zzzzzzzzzzzzzzzzzzzzzz", "album").is_err());
    assert_eq!(
        playlist_uri("spotify:user:synthetic:playlist:0000000000000000000001").unwrap(),
        Some(uri("playlist", 1))
    );
}
#[test]
fn rootlist_preserves_raw_folder_positions_without_assuming_decoration_alignment() {
    let entries = vec![
        "spotify:start-group:synthetic".into(),
        uri("playlist", 1),
        "spotify:end-group:synthetic".into(),
    ];
    let mut value = list_fixture(&entries, 20, true);
    let mut stats = BranchReport::default();
    assert_eq!(
        rootlist(&value.write_to_bytes().unwrap(), &mut stats).unwrap(),
        Some(uri("playlist", 1))
    );
    assert_eq!(
        (stats.root_items, stats.matching_items, stats.folder_markers),
        (3, 1, 2)
    );
    assert!(stats.continuation_present);
    value.contents.as_mut().unwrap().meta_items.pop();
    let mut partial = BranchReport::default();
    assert_eq!(
        rootlist(&value.write_to_bytes().unwrap(), &mut partial).unwrap(),
        Some(uri("playlist", 1))
    );
    assert!(partial.root_schema_valid);
    assert!(!partial.root_geometry.decorations_aligned);
    assert_eq!(partial.decorated_names, 0);
}
#[test]
fn omitted_revision_allows_sampling_but_qualification_is_inconclusive() {
    let mut root = list_fixture(&[uri("playlist", 1)], 1, true);
    root.revision = None;
    let mut context = list_fixture(&[uri("track", 2)], 1, false);
    context.revision = None;
    let mut stats = BranchReport::default();
    assert_eq!(
        rootlist(&root.write_to_bytes().unwrap(), &mut stats).unwrap(),
        Some(uri("playlist", 1))
    );
    assert_eq!(
        playlist_tracks(&context.write_to_bytes().unwrap(), &mut stats).unwrap(),
        vec![uri("track", 2)]
    );
    assert!(stats.root_schema_valid && stats.context_schema_valid);
    assert!(!stats.root_geometry.revision_present && !stats.context_geometry.revision_present);
    assert_eq!(stats.root_geometry.revision_bytes, 0);
    // Even successful subsequent track hydration cannot establish a revision.
    stats.unique_tracks_hydrated = 1;
    let qualified = playlist_sample_qualified(&stats);
    finish(&mut stats, Ok(qualified));
    assert_eq!(stats.outcome, 2);
    assert_eq!(stats.failure_code, 0);
}
#[test]
fn omitted_length_remains_unknown_and_does_not_reject_valid_items() {
    let mut root = list_fixture(&[uri("playlist", 1)], 1, true);
    root.length = None;
    let mut context = list_fixture(&[uri("track", 2)], 1, false);
    context.length = None;
    let mut stats = BranchReport::default();
    assert!(
        rootlist(&root.write_to_bytes().unwrap(), &mut stats)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        playlist_tracks(&context.write_to_bytes().unwrap(), &mut stats)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        (stats.root_geometry.total, stats.context_geometry.total),
        (-1, -1)
    );
    assert!(!stats.root_geometry.length_present && !stats.context_geometry.length_present);
    stats.unique_tracks_hydrated = 1;
    assert!(!playlist_sample_qualified(&stats));
}
#[test]
fn omitted_decorations_do_not_hide_valid_playlist_items() {
    let mut root = list_fixture(&[uri("playlist", 1)], 1, true);
    root.contents.as_mut().unwrap().meta_items.clear();
    let mut stats = BranchReport::default();
    assert_eq!(
        rootlist(&root.write_to_bytes().unwrap(), &mut stats).unwrap(),
        Some(uri("playlist", 1))
    );
    assert!(stats.root_schema_valid);
    assert_eq!(stats.root_geometry.meta_items, 0);
    assert!(!stats.root_geometry.decorations_aligned);
    assert_eq!((stats.matching_items, stats.decorated_names), (1, 0));
}
#[test]
fn present_optional_header_values_keep_bounds_and_empty_revision_is_unknown() {
    let mut value = list_fixture(&[uri("track", 1)], 1, false);
    value.length = Some(-1);
    assert!(
        list(
            &value.write_to_bytes().unwrap(),
            5,
            false,
            &mut ListGeometry::default()
        )
        .is_err()
    );
    value.length = Some(1);
    value.revision = Some(vec![0; 129]);
    assert!(
        list(
            &value.write_to_bytes().unwrap(),
            5,
            false,
            &mut ListGeometry::default()
        )
        .is_err()
    );
    value.revision = Some(Vec::new());
    let mut geometry = ListGeometry::default();
    assert!(list(&value.write_to_bytes().unwrap(), 5, false, &mut geometry).is_ok());
    assert!(geometry.revision_present);
    assert_eq!(geometry.revision_bytes, 0);
}
#[test]
fn list_rejects_nonzero_position_unfinished_empty_and_excess_rows() {
    let mut value = list_fixture(&[uri("track", 1)], 1, false);
    value.contents.as_mut().unwrap().pos = Some(5);
    assert!(
        list(
            &value.write_to_bytes().unwrap(),
            5,
            false,
            &mut ListGeometry::default()
        )
        .is_err()
    );
    assert!(
        list(
            &list_fixture(&[], 5, false).write_to_bytes().unwrap(),
            5,
            false,
            &mut ListGeometry::default()
        )
        .is_err()
    );
    let six = vec![uri("track", 1); 6];
    assert!(
        list(
            &list_fixture(&six, 6, false).write_to_bytes().unwrap(),
            5,
            false,
            &mut ListGeometry::default()
        )
        .is_err()
    );
}
#[test]
fn playlist_keeps_repeated_occurrences_and_skips_episode() {
    let entries = vec![
        uri("track", 1),
        uri("episode", 9),
        uri("track", 1),
        uri("track", 2),
    ];
    let value = list_fixture(&entries, 4, false).write_to_bytes().unwrap();
    let mut stats = BranchReport::default();
    let tracks = playlist_tracks(&value, &mut stats).unwrap();
    assert_eq!(
        tracks,
        vec![uri("track", 1), uri("track", 1), uri("track", 2)]
    );
    assert_eq!(
        unique_window(&tracks, &mut stats),
        vec![uri("track", 1), uri("track", 2)]
    );
    assert_eq!(
        (
            stats.track_occurrences,
            stats.duplicate_occurrences,
            stats.skipped_items
        ),
        (3, 1, 1)
    );
}
#[test]
fn hydration_does_not_scan_past_the_advertised_occurrence_window() {
    let mut tracks = vec![uri("track", 1); ROWS];
    tracks.push(uri("track", 2));
    let mut stats = BranchReport::default();
    assert_eq!(unique_window(&tracks, &mut stats), vec![uri("track", 1)]);
    assert_eq!(stats.track_occurrences, ROWS+1);
    assert_eq!(stats.duplicate_occurrences, ROWS-1);
}
#[test]
fn saved_albums_are_live_album_entries_not_liked_track_albums() {
    use librespot_protocol::collection2v2::CollectionItem;
    let value = PageResponse {
        items: vec![
            CollectionItem {
                uri: uri("track", 1),
                ..Default::default()
            },
            CollectionItem {
                uri: uri("album", 2),
                is_removed: true,
                ..Default::default()
            },
            CollectionItem {
                uri: uri("album", 3),
                ..Default::default()
            },
        ],
        next_page_token: "synthetic-next".into(),
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap();
    let mut stats = BranchReport::default();
    let (album, next) = saved_albums(&value, "", &mut stats).unwrap();
    assert_eq!(album, Some(uri("album", 3)));
    assert_eq!(next, "synthetic-next");
    assert_eq!(
        (stats.root_items, stats.matching_items, stats.skipped_items),
        (3, 1, 2)
    );
}
#[test]
fn sparse_collection_is_inconclusive_and_repeated_cursor_is_refused() {
    let value = PageResponse {
        next_page_token: "synthetic-next".into(),
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap();
    let mut stats = BranchReport::default();
    assert!(saved_albums(&value, "", &mut stats).unwrap().0.is_none());
    finish(&mut stats, Ok(false));
    assert_eq!(stats.outcome, 2);
    assert!(stats.continuation_present);
    assert!(saved_albums(&value, "synthetic-next", &mut stats).is_err());
    let oversized = PageResponse {
        next_page_token: "x".repeat(CURSOR_LIMIT + 1),
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap();
    assert!(saved_albums(&oversized, "", &mut stats).is_err());
}
#[test]
fn album_context_preserves_disc_track_order_and_checks_identity() {
    let album = uri("album", 1);
    let tracks = vec![uri("track", 3), uri("track", 2), uri("track", 3)];
    let mut value = album_fixture(&album, &tracks);
    let mut stats = BranchReport::default();
    assert_eq!(
        album_tracks(&value.write_to_bytes().unwrap(), &album, &mut stats).unwrap(),
        tracks
    );
    assert!(stats.identity_matched);
    assert!(
        album_tracks(
            &value.write_to_bytes().unwrap(),
            &uri("album", 2),
            &mut stats
        )
        .is_err()
    );
    value.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .unwrap()
        .type_url = "type.googleapis.com/wrong.Type".into();
    assert!(album_tracks(&value.write_to_bytes().unwrap(), &album, &mut stats).is_err());
}
#[test]
fn album_and_body_bounds_fail_closed() {
    let album = uri("album", 1);
    let too_many = album_fixture(&album, &vec![uri("track", 2); 257])
        .write_to_bytes()
        .unwrap();
    assert!(album_tracks(&too_many, &album, &mut BranchReport::default()).is_err());
    assert!(decode::<PageResponse>(&vec![0; MAX_BODY + 1]).is_err());
}
#[test]
fn root_username_is_one_encoded_path_component() {
    let url = target_url(
        "https://fixture.spotify.com/",
        "synthetic/with?reserved",
        "",
        &Target::Rootlist,
    )
    .unwrap();
    assert_eq!(
        url.path(),
        "/playlist/v2/user/synthetic%2Fwith%3Freserved/rootlist"
    );
    assert!(
        target_url(
            "https://fixture.invalid/",
            "synthetic",
            "",
            &Target::Rootlist
        )
        .is_err()
    );
}
#[test]
fn report_values_cannot_contain_identifiers_or_provider_text() {
    fn numeric_tree(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Number(_) | serde_json::Value::Bool(_) => true,
            serde_json::Value::Array(a) => a.iter().all(numeric_tree),
            serde_json::Value::Object(o) => o.values().all(numeric_tree),
            _ => false,
        }
    }
    let mut report = ProbeReport {
        schema_version: 1,
        ..Default::default()
    };
    finish(&mut report.albums, Err(Refusal { code: 3, kind: 14 }));
    let value = serde_json::to_value(report).unwrap();
    assert!(numeric_tree(&value));
    assert_eq!(value["requests"].as_array().unwrap().len(), 7);
    assert_eq!(value["audio_requested"], false);
}
