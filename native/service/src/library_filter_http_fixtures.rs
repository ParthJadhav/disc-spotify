// End-to-end native HTTP fixtures. All credentials/content are synthetic.
use super::super::library_browser::FilterRoot;
fn filter_track_metadata(start: usize, count: usize) -> Bytes {
    let uris = (start..start + count)
        .map(|n| uri(n as u128))
        .collect::<Vec<_>>();
    let mut response = BatchedExtensionResponse::parse_from_bytes(
        &generated_metadata(&uris).unwrap_or_else(|_| panic!("filter metadata fixture failed")),
    )
    .unwrap();
    for (index, entity) in response.extended_metadata[0]
        .extension_data
        .iter_mut()
        .enumerate()
    {
        let any = entity.extension_data.as_mut().unwrap();
        let mut track = Track::parse_from_bytes(&any.value).unwrap();
        track.set_name(
            if (start + index) % 3 == 0 {
                "Match"
            } else {
                "Other"
            }
            .into(),
        );
        any.value = track.write_to_bytes().unwrap();
    }
    Bytes::from(response.write_to_bytes().unwrap())
}
fn check_filter_metadata(request: &Request<Bytes>) -> bool {
    catalog_headers(request, true)
        && request.uri().path() == "/extended-metadata/v0/extended-metadata"
        && BatchedEntityRequest::parse_from_bytes(request.body())
            .is_ok_and(|v| !v.entity_request.is_empty() && v.entity_request.len() <= 100)
}
fn check_filter_liked(request: &Request<Bytes>) -> bool {
    catalog_headers(request, false)
        && request.uri().path() == format!("/context-resolve/v1/spotify:user:{USER}:collection")
}
fn check_filter_continuation(request: &Request<Bytes>) -> bool {
    catalog_headers(request, false) && request.uri().path().starts_with("/fixture/filter/")
}
fn liked_filter_page(start: usize, count: usize, more: bool, root: bool) -> Bytes {
    let tracks = (start..start + count)
        .map(|n| json!({"uri":uri(n as u128)}))
        .collect::<Vec<_>>();
    let mut page = json!({"tracks":tracks});
    if more {
        page["nextPageUrl"] = json!(format!("hm://fixture/filter/{}", start + count));
    }
    Bytes::from(
        serde_json::to_vec(&if root {
            json!({"uri":format!("spotify:user:{USER}:collection"),"pages":[page]})
        } else {
            page
        })
        .unwrap(),
    )
}
fn check_filter_collection(request: &Request<Bytes>) -> bool {
    use librespot_protocol::collection2v2::PageRequest;
    collection_headers(request, "/collection/v2/paging")
        && PageRequest::parse_from_bytes(request.body()).is_ok_and(|v| {
            let scanned = if v.pagination_token.is_empty() {
                Some(0)
            } else {
                v.pagination_token
                    .strip_prefix("page-")
                    .and_then(|s| s.parse::<usize>().ok())
                    .and_then(|n| n.checked_sub(1))
            };
            v.username == USER
                && v.set == "collection"
                && scanned.is_some_and(|n| n < 500 && v.limit == (500 - n).min(50) as i32)
        })
}
fn check_filter_rootlist(request: &Request<Bytes>) -> bool {
    origin_matches(request, AP)
        && request.method() == "GET"
        && request.uri().path() == format!("/playlist/v2/user/{USER}/rootlist")
        && request
            .uri()
            .query()
            .is_some_and(|q| q.contains("length=20"))
}
fn check_filter_owner(request: &Request<Bytes>) -> bool {
    catalog_headers(request, false)
        && request.uri().path() == "/user-profile-view/v3/profile/synthetic-owner"
        && request.uri().query() == Some("playlist_limit=0&artist_limit=0")
}
fn filter_album_metadata(start: usize, count: usize) -> Bytes {
    use librespot_protocol::metadata::Album;
    let mut response = BatchedExtensionResponse::new();
    let mut array = EntityExtensionDataArray {
        extension_kind: EnumOrUnknown::new(ExtensionKind::ALBUM_V4),
        header: protobuf::MessageField::some(EntityExtensionDataArrayHeader {
            provider_error_status: 200,
            ..Default::default()
        }),
        ..Default::default()
    };
    for n in start..start + count {
        let album = Album {
            gid: Some(SpotifyId { id: n as u128 }.to_raw().to_vec()),
            name: Some("Album".into()),
            artist: vec![Artist {
                name: Some("Match Artist".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        array.extension_data.push(EntityExtensionData {
            entity_uri: uri(n as u128).replace(":track:", ":album:"),
            header: protobuf::MessageField::some(EntityExtensionDataHeader {
                status_code: 200,
                ..Default::default()
            }),
            extension_data: protobuf::MessageField::some(protobuf::well_known_types::any::Any {
                type_url: format!("type.googleapis.com/{}", Album::descriptor().full_name()),
                value: album.write_to_bytes().unwrap(),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    response.extended_metadata.push(array);
    Bytes::from(response.write_to_bytes().unwrap())
}
async fn exercise_filter(
    steps: Vec<Step>,
    root: FilterRoot,
    query: &str,
    total: usize,
    open: bool,
) {
    use super::super::library_browser::{Action, BrowserCache, native, native_cached};
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut accounting = EventAccounting::new(expected, None);
    let result = {
        let mut operation = Box::pin(async {
            let mut cancel: Cancellation = Box::pin(std::future::pending());
            let mut cache = BrowserCache::default();
            let first = native_cached(
                &session,
                Action::Filter(root, query.into()),
                None,
                &mut cancel,
                &mut cache,
            )
            .await?;
            // A different query must reuse this completed root scan. The finite
            // HTTP script has no requests for this operation.
            let cached = native_cached(
                &session,
                Action::Filter(root, "zz absent".into()),
                Some(&first),
                &mut cancel,
                &mut cache,
            )
            .await?;
            assert!(cached.view().entries.is_empty());
            assert!(cached.tracks().is_empty());
            assert_eq!(first.view().view, "filter");
            assert_eq!(first.view().title, query);
            assert_eq!(first.view().filter_root, Some(root));
            assert!(!first.view().scanning);
            if root == FilterRoot::Liked && total > 0 {
                let (rows, tail, position) = first.filtered_liked(0)?.unwrap();
                assert_eq!(position, 2);
                crate::enrollment::assert_filter_queue_seed(&first, 0);
                assert_eq!(rows.len(), 2000);
                let shared = std::sync::Arc::downgrade(&rows);
                let (mut context, items, chosen) =
                    super::super::queue_provider::QueueContext::filtered_liked(
                        rows, tail, position,
                    )?;
                let scan_owners = shared.strong_count();
                assert_eq!(chosen, 2);
                assert_eq!(items[chosen], uri(3));
                assert_eq!(items[chosen + 1], uri(4));
                assert_eq!(items[chosen - 1], uri(2));
                context.retain(|uri| uri == items.last().unwrap());
                let mut next = context.next(&session, &[], &mut cancel).await?;
                assert_eq!(next.rows[0].uri, uri(21));
                assert!(!next.radio);
                while next.rows.last().is_some_and(|r| r.uri != uri(2000)) {
                    context.retain(|_| false);
                    next = context.next(&session, &[], &mut cancel).await?;
                    assert!(!next.rows.is_empty());
                }
                assert_eq!(shared.strong_count(), scan_owners - 1);
                context.retain(|_| false);
                let beyond = context.next(&session, &[], &mut cancel).await?;
                assert_eq!(beyond.rows[0].uri, uri(2001));
                assert!(!beyond.radio);
            }
            let mut page = first.clone();
            let mut count = 0;
            loop {
                count += if root == FilterRoot::Liked {
                    page.tracks().len()
                } else {
                    page.view().entries.len()
                };
                if !page.has_more() {
                    break;
                }
                page = native(&session, Action::Next, Some(&page), &mut cancel).await?;
                if root == FilterRoot::Liked && page.offset() == 20 {
                    let (_, _, position) = page.filtered_liked(1)?.unwrap();
                    assert_eq!(position, 65);
                    crate::enrollment::assert_filter_queue_seed(&page, 1);
                }
            }
            assert_eq!(count, total);
            if page.view().can_previous {
                let previous = native(&session, Action::Previous, Some(&page), &mut cancel).await?;
                assert_eq!(previous.offset() + ROWS as u32, page.offset());
            }
            if open && total > 0 {
                let opened = native(&session, Action::Open(0), Some(&first), &mut cancel).await?;
                assert_eq!(
                    opened.view().view,
                    if root == FilterRoot::Albums {
                        "album"
                    } else {
                        "playlist"
                    }
                );
                assert!(
                    super::super::queue_provider::QueueContext::library(&opened, opened.tracks())
                        .is_ok()
                );
                let back = native(&session, Action::Back, Some(&opened), &mut cancel).await?;
                assert_eq!(
                    serde_json::to_value(back.view()).unwrap(),
                    serde_json::to_value(first.view()).unwrap()
                );
            }
            let back = native(&session, Action::Back, Some(&first), &mut cancel).await?;
            assert_eq!(
                back.view().view,
                match root {
                    FilterRoot::Liked => "tracks",
                    FilterRoot::Albums => "albums",
                    FilterRoot::Playlists => "playlists",
                }
            );
            if root == FilterRoot::Liked {
                let mut restored = back.liked_root().unwrap();
                restored.rebind(&"a".repeat(32), 50);
                assert!(restored.matches(
                    &Root::Collection,
                    &Binding::native(&session, "a".repeat(32), 50)?,
                    50
                ));
            } else {
                assert_eq!(back.view().entries.len(), 20);
            }
            // A new native session identity clears all per-session scan/owner
            // state even if the account and browser username are unchanged.
            session.set_session_id("synthetic-replacement-session");
            native_cached(
                &session,
                Action::Back,
                Some(&first),
                &mut cancel,
                &mut cache,
            )
            .await?;
            assert!(cache.is_empty());
            Ok::<_, Failure>(())
        });
        drive(operation.as_mut(), &mut control, &mut accounting).await
    };
    drain(&mut control, &mut accounting);
    let finished = control.finish().await;
    session.shutdown();
    assert!(finished.is_ok(), "filter HTTP script incomplete");
    assert!(result.is_ok(), "filter operation failed");
    assert_eq!(accounting.requests, expected);
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v85_http_liked_bound_match_cap_paging_selection_and_cached_back() {
    let mut steps = bootstrap();
    steps.push(step(
        AP,
        check_filter_liked,
        Reply::ok(liked_filter_page(1, 200, true, true)),
    ));
    for start in (1..=2000).step_by(100) {
        if start % 200 == 101 {
            steps.push(step(
                AP,
                check_filter_continuation,
                Reply::ok(liked_filter_page(start + 100, 200, true, false)),
            ));
        }
        steps.push(step(
            AP,
            check_filter_metadata,
            Reply::ok(filter_track_metadata(start, 100)),
        ));
    }
    steps.push(step(
        AP,
        check_filter_metadata,
        Reply::ok(filter_track_metadata(2001, ROWS)),
    ));
    exercise_filter(steps, FilterRoot::Liked, "mAtCh", 200, false).await;
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v85_http_album_bound_artist_match_open_back() {
    use librespot_protocol::collection2v2::{CollectionItem, PageResponse};
    let mut steps = bootstrap();
    for (start, count) in std::iter::once((1, 1))
        .chain((2..452).step_by(50).map(|n| (n, 50)))
        .chain(std::iter::once((452, 49)))
    {
        let page = PageResponse {
            items: (start..start + count)
                .map(|n| CollectionItem {
                    uri: uri(n as u128).replace(":track:", ":album:"),
                    ..Default::default()
                })
                .collect(),
            next_page_token: format!("page-{}", start + count),
            sync_token: "stable".into(),
            ..Default::default()
        };
        steps.push(step(
            AP,
            check_filter_collection,
            Reply::ok(Bytes::from(page.write_to_bytes().unwrap())),
        ));
        for offset in (0..count).step_by(50) {
            steps.push(step(
                AP,
                check_filter_metadata,
                Reply::ok(filter_album_metadata(
                    start + offset,
                    (count - offset).min(50),
                )),
            ));
        }
    }
    steps.push(step(
        AP,
        check_discovery_album,
        Reply::ok(discovery_extension(
            discovery_uri("album"),
            ExtensionKind::ALBUM_V4,
            discovery_album(),
        )),
    ));
    steps.push(step(AP, check_metadata, Reply::ok(metadata_body())));
    exercise_filter(steps, FilterRoot::Albums, "match", 200, true).await;
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v85_http_playlist_bound_owner_name_match_open_back() {
    use librespot_protocol::playlist4_external::{
        Item, ListAttributes, ListItems, MetaItem, SelectedListContent,
    };
    let mut steps = bootstrap();
    for start in (0..500).step_by(ROWS) {
        let list = SelectedListContent {
            length: Some(520),
            revision: Some(vec![1]),
            contents: protobuf::MessageField::some(ListItems {
                pos: Some(start as i32),
                truncated: Some(true),
                items: (start + 1..=start + 20)
                    .map(|n| Item {
                        uri: Some(uri(n as u128).replace(":track:", ":playlist:")),
                        ..Default::default()
                    })
                    .collect(),
                meta_items: (0..20)
                    .map(|_| MetaItem {
                        attributes: protobuf::MessageField::some(ListAttributes {
                            name: Some("Playlist".into()),
                            ..Default::default()
                        }),
                        owner_username: Some("synthetic-owner".into()),
                        status_code: Some(200),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        steps.push(step(
            AP,
            check_filter_rootlist,
            Reply::ok(Bytes::from(list.write_to_bytes().unwrap())),
        ));
        if start == 0 {
            steps.push(step(
                AP,
                check_filter_owner,
                Reply::ok(Bytes::from_static(br#"{"name":"Match Owner"}"#)),
            ));
        }
    }
    let playlist = SelectedListContent {
        length: Some(0),
        contents: protobuf::MessageField::some(ListItems {
            pos: Some(0),
            truncated: Some(false),
            ..Default::default()
        }),
        ..Default::default()
    };
    steps.push(step(
        AP,
        check_discovery_playlist,
        Reply::ok(Bytes::from(playlist.write_to_bytes().unwrap())),
    ));
    exercise_filter(steps, FilterRoot::Playlists, "match", 200, true).await;
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v85_http_empty_filter_is_success() {
    let mut steps = bootstrap();
    steps.push(step(
        AP,
        check_filter_liked,
        Reply::ok(liked_filter_page(1, 20, false, true)),
    ));
    steps.push(step(
        AP,
        check_filter_metadata,
        Reply::ok(filter_track_metadata(1, 20)),
    ));
    exercise_filter(steps, FilterRoot::Liked, "absent", 0, false).await;
}

fn owner_fixture_list() -> Bytes {
    use librespot_protocol::playlist4_external::{
        Item, ListAttributes, ListItems, MetaItem, SelectedListContent,
    };
    let list = SelectedListContent {
        length: Some(20),
        revision: Some(vec![1]),
        contents: protobuf::MessageField::some(ListItems {
            pos: Some(0),
            truncated: Some(false),
            items: (1..=20)
                .map(|n| Item {
                    uri: Some(uri(n).replace(":track:", ":playlist:")),
                    ..Default::default()
                })
                .collect(),
            meta_items: (0..20)
                .map(|n| MetaItem {
                    owner_username: Some(format!("synthetic-owner-{n}")),
                    status_code: Some(200),
                    attributes: protobuf::MessageField::some(ListAttributes {
                        name: Some(if n < 8 { "Playlist" } else { "Title Match" }.into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }),
        ..Default::default()
    };
    Bytes::from(list.write_to_bytes().unwrap())
}
fn check_any_filter_owner(request: &Request<Bytes>) -> bool {
    catalog_headers(request, false)
        && request
            .uri()
            .path()
            .starts_with("/user-profile-view/v3/profile/synthetic-owner-")
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v85_http_multiple_owners_soft_404_429_lookup_cap_and_session_lru() {
    use super::super::library_browser::{Action, BrowserCache, native_cached};
    let mut steps = bootstrap();
    steps.push(step(
        AP,
        check_filter_rootlist,
        Reply::ok(owner_fixture_list()),
    ));
    for n in 0..8 {
        steps.push(step(
            AP,
            check_any_filter_owner,
            match n {
                0 => Reply::response(StatusCode::NOT_FOUND, vec![]),
                1 => Reply::response(StatusCode::TOO_MANY_REQUESTS, vec![]),
                _ => Reply::ok(Bytes::from(
                    serde_json::to_vec(&json!({"name":"é".repeat(100)})).unwrap(),
                )),
            },
        ));
    }
    // TTL expires the scan, while all eight profile results (including errors)
    // stay cached. The scan's eight new lookups apply to remaining owners.
    steps.push(step(
        AP,
        check_filter_rootlist,
        Reply::ok(owner_fixture_list()),
    ));
    for _ in 0..8 {
        steps.push(step(
            AP,
            check_any_filter_owner,
            Reply::ok(Bytes::from_static(br#"{"name":"Owner"}"#)),
        ));
    }
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut accounting = EventAccounting::new(expected, None);
    let mut cache = BrowserCache::default();
    let result = {
        let mut operation = Box::pin(async {
            let mut cancel: Cancellation = Box::pin(std::future::pending());
            let first = native_cached(
                &session,
                Action::Filter(FilterRoot::Playlists, "match".into()),
                None,
                &mut cancel,
                &mut cache,
            )
            .await?;
            assert_eq!(first.view().entries.len(), 12); // title-only beyond eight profiles
            let owners = native_cached(
                &session,
                Action::Filter(FilterRoot::Playlists, "é".into()),
                Some(&first),
                &mut cancel,
                &mut cache,
            )
            .await?;
            assert_eq!(owners.view().entries.len(), 6);
            assert!(owners.view().entries.iter().all(|r| r.artist.len() == 96));
            let back = native_cached(
                &session,
                Action::Back,
                Some(&first),
                &mut cancel,
                &mut cache,
            )
            .await?;
            assert!(back.view().entries.iter().all(|r| r.artist.is_empty()));
            tokio::time::advance(Duration::from_secs(601)).await;
            native_cached(
                &session,
                Action::Filter(FilterRoot::Playlists, "match".into()),
                None,
                &mut cancel,
                &mut cache,
            )
            .await?;
            Ok::<_, Failure>(())
        });
        loop {
            tokio::select! { biased;
                event = control.next_event() => count_event(event.unwrap(), &mut accounting),
                value = operation.as_mut() => break value,
            }
        }
    };
    drain(&mut control, &mut accounting);
    assert!(control.finish().await.is_ok());
    session.shutdown();
    assert!(result.is_ok());
    assert_eq!(accounting.requests, expected);
}

// Hold a real scan in its second metadata batch: the first three requests take
// eight seconds each, so the 30s operation cap wins over the 10s request cap.
async fn interrupted_filter(timeout: bool, invalidate: bool) {
    use super::super::library_browser::{Action, BrowserCache, native_cached};
    let mut steps = bootstrap();
    let point = HoldPoint::Headers;
    steps.push(step(
        AP,
        check_filter_liked,
        Reply::ok(liked_filter_page(1, 200, true, true)).with_hold(point),
    ));
    steps.push(step(
        AP,
        check_filter_metadata,
        Reply::ok(filter_track_metadata(1, 100)).with_hold(point),
    ));
    steps.push(step(
        AP,
        check_filter_continuation,
        Reply::ok(liked_filter_page(201, 200, true, false)).with_hold(point),
    ));
    let held = steps.len();
    steps.push(step(
        AP,
        check_filter_metadata,
        if invalidate {
            Reply::ok(filter_track_metadata(101, 100)).with_hold(point)
        } else {
            Reply::ok(filter_track_metadata(101, 100)).expect_cancel(point)
        },
    ));
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut cache = BrowserCache::default();
    let mut accounting = EventAccounting::new(expected, (!invalidate).then_some((held, point)));
    let (send, recv) = oneshot::channel();
    let mut send = Some(send);
    let mut cancel: Cancellation = Box::pin(async move {
        let _ = recv.await;
        Ok(())
    });
    let started = tokio::time::Instant::now();
    let result = {
        let mut operation = Box::pin(native_cached(
            &session,
            Action::Filter(FilterRoot::Liked, "match".into()),
            None,
            &mut cancel,
            &mut cache,
        ));
        loop {
            tokio::select! { biased;
                event = control.next_event() => {
                    let event = event.expect("filter event stream closed");
                    let hold = match event { Event::Held {step, point} => Some((step, point)), _ => None };
                    count_event(event, &mut accounting);
                    if let Some((step, point)) = hold {
                        if step != held {
                            if timeout { tokio::time::advance(Duration::from_secs(8)).await; }
                            control.release(step, point).unwrap();
                        } else if timeout {
                            tokio::time::advance(Duration::from_secs(6)).await;
                        } else {
                            if invalidate { session.shutdown(); control.release(step, point).unwrap(); }
                            else { send.take().unwrap().send(()).unwrap(); }
                        }
                    }
                },
                value = operation.as_mut() => break value,
            }
        }
    };
    if timeout {
        assert_eq!(started.elapsed(), Duration::from_secs(30));
    }
    assert!(matches!(result, Err(error) if error.kind == if timeout {4} else {1}));
    assert!(cache.is_empty());
    while !invalidate && !accounting.expected_disconnect_observed {
        count_event(control.next_event().await.unwrap(), &mut accounting);
    }
    drain(&mut control, &mut accounting);
    assert!(control.finish().await.is_ok());
    session.shutdown();
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v85_http_scan_30_second_deadline() {
    interrupted_filter(true, false).await;
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v85_http_cancel_mid_scan_never_caches_partial_rows() {
    interrupted_filter(false, false).await;
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v85_http_session_invalidation_mid_scan() {
    interrupted_filter(false, true).await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v85_http_empty_continuations_cannot_exhaust_the_service() {
    use super::super::library_browser::{Action, BrowserCache, native_cached};
    use librespot_protocol::collection2v2::PageResponse;
    for (root, requests) in [(FilterRoot::Liked, 192), (FilterRoot::Albums, 64)] {
        let mut steps = bootstrap();
        for page in 0..requests {
            if root == FilterRoot::Liked {
                let check = if page == 0 { check_filter_liked } else { check_filter_continuation };
                steps.push(step(AP, check, Reply::ok(liked_filter_page(page + 1, 0, true, page == 0))));
            } else {
                let body = PageResponse {
                    next_page_token: format!("page-{}", page + 2),
                    sync_token: "stable".into(),
                    ..Default::default()
                };
                steps.push(step(AP, check_filter_collection, Reply::ok(Bytes::from(body.write_to_bytes().unwrap()))));
            }
        }
        let expected = steps.len();
        let (session, mut control) = session(steps);
        let mut accounting = EventAccounting::new(expected, None);
        let mut cache = BrowserCache::default();
        let mut cancel: Cancellation = Box::pin(std::future::pending());
        let result = {
            let mut operation = Box::pin(native_cached(
                &session, Action::Filter(root, "match".into()), None, &mut cancel, &mut cache,
            ));
            drive(operation.as_mut(), &mut control, &mut accounting).await
        };
        drain(&mut control, &mut accounting);
        assert!(control.finish().await.is_ok());
        session.shutdown();
        assert!(matches!(result, Err(e) if e.phase == "library_limit"));
        assert_eq!(accounting.requests, expected);
        assert!(cache.is_empty());
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v85_playlist_filter_back_then_next_hides_owner_names_across_folder_gap() {
    use super::super::library_browser::{Action, BrowserCache, native_cached};
    use librespot_protocol::playlist4_external::SelectedListContent;
    let mut steps = bootstrap();
    for offset in [0, ROWS] {
        let mut list = SelectedListContent::parse_from_bytes(&owner_fixture_list()).unwrap();
        list.length = Some(40);
        let page = list.contents.as_mut().unwrap();
        page.pos = Some(offset as i32);
        page.truncated = Some(offset == 0);
        for (i, (item, meta)) in page.items.iter_mut().zip(&mut page.meta_items).enumerate() {
            let n = offset + i + 1;
            item.uri = Some(if n == 1 {
                "spotify:start-group:synthetic".into()
            } else {
                uri(n as u128).replace(":track:", ":playlist:")
            });
            meta.owner_username = Some("synthetic-owner".into());
            meta.attributes.as_mut().unwrap().name = Some(format!("List {n}"));
        }
        steps.push(step(AP, check_filter_rootlist, Reply::ok(Bytes::from(list.write_to_bytes().unwrap()))));
        if offset == 0 {
            steps.push(step(AP, check_filter_owner, Reply::ok(Bytes::from_static(br#"{"name":"Owner"}"#))));
        }
    }
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut accounting = EventAccounting::new(expected, None);
    let result = {
        let mut operation = Box::pin(async {
            let mut cancel: Cancellation = Box::pin(std::future::pending());
            let mut cache = BrowserCache::default();
            let first = native_cached(&session, Action::Filter(FilterRoot::Playlists, "owner".into()),
                None, &mut cancel, &mut cache).await?;
            let matches = native_cached(&session, Action::Next, Some(&first), &mut cancel, &mut cache).await?;
            let back = native_cached(&session, Action::Back, Some(&matches), &mut cancel, &mut cache).await?;
            let next = native_cached(&session, Action::Next, Some(&back), &mut cancel, &mut cache).await?;
            Ok::<_, Failure>((matches.view(), back.view(), next.view()))
        });
        drive(operation.as_mut(), &mut control, &mut accounting).await
    };
    drain(&mut control, &mut accounting);
    assert!(control.finish().await.is_ok());
    session.shutdown();
    assert_eq!(accounting.requests, expected);
    let (matches, back, next) = result.ok().unwrap();
    assert_eq!(matches.entries.len(), 19);
    assert!(matches.entries.iter().all(|row| row.artist == "Owner"));
    assert_eq!(back.entries.len(), ROWS);
    assert_eq!(back.entries[19].title, "List 21");
    assert_eq!(next.entries.len(), 19);
    assert_eq!(next.entries[0].title, "List 22");
    assert!(back.entries.iter().chain(&next.entries).all(|row| row.artist.is_empty()));
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn album_navigation_reuses_pending_rows_and_recovers_after_a_cursor_cycle() {
    use super::super::library_browser::{Action, native};
    use librespot_protocol::collection2v2::{CollectionItem, PageResponse};
    let collection = |start: usize, end: usize, next: &str| {
        let page = PageResponse {
            items: (start..end)
                .map(|n| CollectionItem {
                    uri: uri(n as u128).replace(":track:", ":album:"),
                    ..Default::default()
                })
                .collect(),
            next_page_token: next.into(),
            sync_token: "stable".into(),
            ..Default::default()
        };
        step(AP, check_filter_collection, Reply::ok(Bytes::from(page.write_to_bytes().unwrap())))
    };
    let metadata = |start| step(AP, check_filter_metadata, Reply::ok(filter_album_metadata(start, ROWS)));
    let mut steps = bootstrap();
    steps.extend([
        collection(1, 51, "page-51"),
        metadata(1),
        metadata(21),
        collection(51, 61, "page-61"),
        metadata(41),
        collection(61, 81, "page-51"), // Older checkpoint, not the immediately preceding token.
        metadata(21), // Previous uses 20 of the original 30 pending rows.
        collection(51, 61, "page-61"),
        metadata(41),
        collection(61, 81, ""),
        metadata(61),
    ]);
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut accounting = EventAccounting::new(expected, None);
    let result = {
        let mut operation = Box::pin(async {
            let mut cancel: Cancellation = Box::pin(std::future::pending());
            let first = native(&session, Action::Albums, None, &mut cancel).await?;
            let second = native(&session, Action::Next, Some(&first), &mut cancel).await?;
            let third = native(&session, Action::Next, Some(&second), &mut cancel).await?;
            let cycle = native(&session, Action::Next, Some(&third), &mut cancel).await;
            assert!(matches!(cycle, Err(e) if e.phase == "library_browser" && e.kind == 3));
            let back = native(&session, Action::Previous, Some(&third), &mut cancel).await?;
            let again = native(&session, Action::Next, Some(&back), &mut cancel).await?;
            let last = native(&session, Action::Next, Some(&again), &mut cancel).await?;
            for (page, offset) in [(&first, 0), (&second, 20), (&third, 40), (&back, 20), (&again, 40), (&last, 60)] {
                assert_eq!(page.offset(), offset);
                assert_eq!(page.view().entries.len(), ROWS);
                assert_eq!(page.has_more(), offset < 60);
            }
            Ok::<_, Failure>(())
        });
        drive(operation.as_mut(), &mut control, &mut accounting).await
    };
    drain(&mut control, &mut accounting);
    assert!(control.finish().await.is_ok());
    session.shutdown();
    assert_eq!(accounting.requests, expected);
    assert!(result.is_ok());
}
