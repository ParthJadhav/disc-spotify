// Included inside the existing offline native HTTP harness: no live Spotify or device.
const PATHFINDER_ORIGIN: &str = "https://api-partner.spotify.com";
fn check_discovery_search(request: &Request<Bytes>) -> bool {
    check_search_query(request, "offline", None)
}
fn check_search_query(request: &Request<Bytes>, query: &str, slot: Option<usize>) -> bool {
    use super::super::library_browser::SEARCH_HASHES;
    let header = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok());
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(request.body()) else { return false; };
    origin_matches(request, PATHFINDER_ORIGIN)
        && request.method() == "POST"
        && request.uri().path() == "/pathfinder/v2/query"
        && request.uri().query().is_none()
        && header("authorization") == Some("Bearer disc-synthetic-access-token")
        && header("client-token") == Some(CLIENT_TOKEN)
        && header("content-type") == Some("application/json;charset=UTF-8")
        && header("content-length").and_then(|v| v.parse::<usize>().ok()) == Some(request.body().len())
        && body["operationName"] == "searchDesktop"
        && body["variables"]["searchTerm"] == query
        && slot.is_none_or(|n| body["extensions"]["persistedQuery"]["sha256Hash"] == SEARCH_HASHES[n])
        && body["variables"]["limit"] == ROWS
}
// pathfinder is a fixed host: the spclient apresolve happens only at the first spclient request after the search
fn search_bootstrap(reply: Option<Reply>) -> Vec<Step> {
    let mut steps = bootstrap();
    let apresolve = steps.remove(0);
    if let Some(reply) = reply {
        steps.push(step(PATHFINDER_ORIGIN, check_discovery_search, reply));
    }
    steps.push(apresolve);
    steps
}
fn discovery_uri(kind: &str) -> String {
    uri(1).replace(":track:", &format!(":{kind}:"))
}
fn discovery_metadata_request(request: &Request<Bytes>, kind: ExtensionKind, entity: &str) -> bool {
    if !catalog_headers(request, true)
        || request.uri().path() != "/extended-metadata/v0/extended-metadata"
    {
        return false;
    }
    let Ok(value) = BatchedEntityRequest::parse_from_bytes(request.body()) else {
        return false;
    };
    value.entity_request.len() == 1
        && value.entity_request[0].entity_uri == entity
        && value.entity_request[0].query.len() == 1
        && value.entity_request[0].query[0].extension_kind.enum_value() == Ok(kind)
}
fn check_discovery_artist(request: &Request<Bytes>) -> bool {
    discovery_metadata_request(request, ExtensionKind::ARTIST_V4, &discovery_uri("artist"))
}
fn check_discovery_album(request: &Request<Bytes>) -> bool {
    discovery_metadata_request(request, ExtensionKind::ALBUM_V4, &discovery_uri("album"))
}
fn discovery_extension<M: MessageFull>(entity: String, kind: ExtensionKind, message: M) -> Bytes {
    use protobuf::{MessageField, well_known_types::any::Any};
    Bytes::from(
        BatchedExtensionResponse {
            extended_metadata: vec![EntityExtensionDataArray {
                extension_kind: EnumOrUnknown::new(kind),
                header: MessageField::some(EntityExtensionDataArrayHeader {
                    provider_error_status: 200,
                    ..Default::default()
                }),
                extension_data: vec![EntityExtensionData {
                    entity_uri: entity,
                    header: MessageField::some(EntityExtensionDataHeader {
                        status_code: 200,
                        ..Default::default()
                    }),
                    extension_data: MessageField::some(Any {
                        type_url: format!("type.googleapis.com/{}", M::descriptor().full_name()),
                        value: message.write_to_bytes().unwrap(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }
        .write_to_bytes()
        .unwrap(),
    )
}
fn discovery_search_body() -> Bytes {
    let tracks = (1..=ROWS)
        .map(|n| json!({"item":{"data":{"__typename":"Track","uri":uri(n as u128),"name":"Track"}}}))
        .collect::<Vec<_>>();
    Bytes::from(serde_json::to_vec(&json!({"data":{"searchV2":{
        "tracksV2":{"items":tracks},
        "artists":{"items":[{"data":{"__typename":"Artist","uri":discovery_uri("artist"),"profile":{"name":"Artist"}}}]},
        "albumsV2":{"items":[{"data":{"__typename":"Album","uri":discovery_uri("album"),"name":"Album"}}]},
        "playlists":{"items":[{"data":{"__typename":"Playlist","uri":discovery_uri("playlist"),"name":"Playlist"}}]}
    }}})).unwrap())
}
fn discovery_album() -> librespot_protocol::metadata::Album {
    use librespot_protocol::metadata::{Album, Disc};
    Album {
        gid: Some(SpotifyId { id: 1 }.to_raw().to_vec()),
        name: Some("Album".into()),
        disc: vec![Disc {
            track: (1..=ROWS)
                .map(|n| Track {
                    gid: Some(SpotifyId { id: n as u128 }.to_raw().to_vec()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }],
        ..Default::default()
    }
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v82_http_search_artist_tracks_albums_and_nested_back() {
    use super::super::library_browser::{Action, native};
    use librespot_protocol::metadata::{AlbumGroup, TopTracks};
    let artist = Artist {
        gid: Some(SpotifyId { id: 1 }.to_raw().to_vec()),
        name: Some("Artist".into()),
        top_track: vec![TopTracks {
            track: (1..=ROWS)
                .map(|n| Track {
                    gid: Some(SpotifyId { id: n as u128 }.to_raw().to_vec()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }],
        album_group: vec![AlbumGroup {
            album: vec![discovery_album()],
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut steps = search_bootstrap(Some(Reply::ok(discovery_search_body())));
    steps.push(step(AP, check_metadata, Reply::ok(metadata_body())));
    steps.push(step(
        AP,
        check_discovery_artist,
        Reply::ok(discovery_extension(
            discovery_uri("artist"),
            ExtensionKind::ARTIST_V4,
            artist,
        )),
    ));
    steps.push(step(AP, check_metadata, Reply::ok(metadata_body())));
    for _ in 0..2 {
        steps.push(step(
            AP,
            check_discovery_album,
            Reply::ok(discovery_extension(
                discovery_uri("album"),
                ExtensionKind::ALBUM_V4,
                discovery_album(),
            )),
        ));
    }
    steps.push(step(AP, check_metadata, Reply::ok(metadata_body())));
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut cancel: Cancellation = Box::pin(std::future::pending());
    let mut accounting = EventAccounting::new(expected, None);
    let result = {
        let mut operation = Box::pin(async {
            let root = native(
                &session,
                Action::Search("offline".into()),
                None,
                &mut cancel,
            )
            .await?;
            let top = native(&session, Action::Open(0), Some(&root), &mut cancel).await?;
            assert_eq!(top.tracks().len(), 20);
            let root = native(&session, Action::Back, Some(&top), &mut cancel).await?;
            let artists = native(&session, Action::Open(1), Some(&root), &mut cancel).await?;
            let artist = native(&session, Action::Open(0), Some(&artists), &mut cancel).await?;
            let tracks = native(&session, Action::Open(0), Some(&artist), &mut cancel).await?;
            assert_eq!(tracks.tracks().len(), 20);
            let artist = native(&session, Action::Back, Some(&tracks), &mut cancel).await?;
            let albums = native(&session, Action::Open(1), Some(&artist), &mut cancel).await?;
            let context = native(&session, Action::Open(0), Some(&albums), &mut cancel).await?;
            assert_eq!(context.view().view, "album");
            assert_eq!(context.tracks().len(), 20);
            assert!(context.queue_snapshot().is_ok());
            let mut back = context;
            for view in ["albums", "artist", "artists", "search"] {
                back = native(&session, Action::Back, Some(&back), &mut cancel).await?;
                assert_eq!(back.view().view, view);
            }
            Ok::<_, Failure>(())
        });
        drive(operation.as_mut(), &mut control, &mut accounting).await
    };
    drain(&mut control, &mut accounting);
    let finished = control.finish().await;
    session.shutdown();
    assert!(finished.is_ok());
    assert!(result.is_ok());
    assert_eq!(accounting.requests, expected);
}
fn check_discovery_playlist(request: &Request<Bytes>) -> bool {
    origin_matches(request, AP)
        && request.method() == "GET"
        && request.body().is_empty()
        && request.uri().path() == format!("/playlist/v2/playlist/{}", &uri(1)[14..])
        && request
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            == Some("Bearer disc-synthetic-access-token")
        && request
            .headers()
            .get("client-token")
            .and_then(|v| v.to_str().ok())
            == Some(CLIENT_TOKEN)
        && ["accept", "content-type"].into_iter().all(|key| {
            request.headers().get(key).and_then(|v| v.to_str().ok())
                == Some("application/x-protobuf")
        })
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v82_http_search_playlists_open_existing_queue_context() {
    use super::super::library_browser::{Action, native};
    use librespot_protocol::playlist4_external::{Item, ListItems, SelectedListContent};
    use protobuf::MessageField;
    let playlist = SelectedListContent {
        length: Some(20),
        revision: Some(vec![1]),
        contents: MessageField::some(ListItems {
            pos: Some(0),
            truncated: Some(false),
            items: (1..=20)
                .map(|n| Item {
                    uri: Some(uri(n)),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut steps = search_bootstrap(Some(Reply::ok(discovery_search_body())));
    steps.push(step(
        AP,
        check_discovery_playlist,
        Reply::ok(Bytes::from(playlist.write_to_bytes().unwrap())),
    ));
    steps.push(step(AP, check_metadata, Reply::ok(metadata_body())));
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut cancel: Cancellation = Box::pin(std::future::pending());
    let mut accounting = EventAccounting::new(expected, None);
    let result = {
        let mut operation = Box::pin(async {
            let root = native(
                &session,
                Action::Search("offline".into()),
                None,
                &mut cancel,
            )
            .await?;
            let playlists = native(&session, Action::Open(3), Some(&root), &mut cancel).await?;
            let context = native(&session, Action::Open(0), Some(&playlists), &mut cancel).await?;
            assert_eq!(context.view().view, "playlist");
            assert_eq!(context.tracks().len(), 20);
            assert!(context.queue_snapshot().is_ok());
            Ok::<_, Failure>(())
        });
        drive(operation.as_mut(), &mut control, &mut accounting).await
    };
    drain(&mut control, &mut accounting);
    let finished = control.finish().await;
    session.shutdown();
    assert!(finished.is_ok());
    assert!(result.is_ok());
    assert_eq!(accounting.requests, expected);
}

fn check_recent_track(request: &Request<Bytes>) -> bool {
    discovery_metadata_request(request, ExtensionKind::TRACK_V4, &uri(1))
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v82_http_recent_local_paging_open_track_and_back() {
    use super::super::library_browser::{Action, Browser, native};
    let track = Track {
        gid: Some(SpotifyId { id: 1 }.to_raw().to_vec()),
        name: Some("Track".into()),
        duration: Some(1234),
        ..Default::default()
    };
    let mut steps = bootstrap();
    steps.push(step(
        AP,
        check_recent_track,
        Reply::ok(discovery_extension(uri(1), ExtensionKind::TRACK_V4, track)),
    ));
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut cancel: Cancellation = Box::pin(std::future::pending());
    let mut accounting = EventAccounting::new(expected, None);
    let result = {
        let mut operation = Box::pin(async {
            let history = (1..=32)
                .map(|n| CatalogRow {
                    uri: uri(n),
                    title: "Track".into(),
                    artist: "Artist".into(),
                    art: Default::default(),
                    duration_ms: None,
                })
                .collect::<Vec<_>>();
            let root = Browser::recent(USER, &history)?;
            let next = native(&session, Action::Next, Some(&root), &mut cancel).await?;
            assert_eq!(next.offset(), 20);
            assert_eq!(next.view().entries.len(), 12);
            assert!(!next.has_more());
            let previous = native(&session, Action::Previous, Some(&next), &mut cancel).await?;
            assert_eq!(previous.offset(), 0);
            assert_eq!(previous.view().entries.len(), 20);
            assert!(previous.has_more());
            let track = native(&session, Action::Open(0), Some(&previous), &mut cancel).await?;
            assert_eq!(track.view().view, "track");
            assert_eq!(track.tracks()[0].uri, uri(1));
            assert_eq!(track.tracks()[0].duration_ms, Some(1234));
            let back = native(&session, Action::Back, Some(&track), &mut cancel).await?;
            assert_eq!(back.view().entries.len(), 20);
            Ok::<_, Failure>(())
        });
        drive(operation.as_mut(), &mut control, &mut accounting).await
    };
    drain(&mut control, &mut accounting);
    let finished = control.finish().await;
    session.shutdown();
    assert!(finished.is_ok());
    assert!(result.is_ok());
    assert_eq!(accounting.requests, expected);
}
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn v82_http_search_refusal_never_publishes_a_partial_browser() {
    use super::super::library_browser::{Action, native};
    let mut steps = search_bootstrap(Some(Reply::response(StatusCode::FORBIDDEN, Vec::new())));
    steps.pop();   // nothing after a refusal resolves spclient
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut cancel: Cancellation = Box::pin(std::future::pending());
    let mut accounting = EventAccounting::new(expected, None);
    let result = {
        let mut operation = Box::pin(native(
            &session,
            Action::Search("offline".into()),
            None,
            &mut cancel,
        ));
        drive(operation.as_mut(), &mut control, &mut accounting).await
    };
    drain(&mut control, &mut accounting);
    let finished = control.finish().await;
    session.shutdown();
    assert!(finished.is_ok());
    assert!(result.is_err());
    assert_eq!(accounting.requests, expected);
}

#[tokio::test(flavor="current_thread",start_paused=true)]
async fn search_http_accepts_a_360kb_categorized_reply() {
    use super::super::library_browser::{Action,native};
    let mut body:serde_json::Value=serde_json::from_slice(&discovery_search_body()).unwrap();
    body["presentation"]=json!("x".repeat(360_000));
    let body=Bytes::from(serde_json::to_vec(&body).unwrap());
    assert!((360_000..370_000).contains(&body.len()));
    let mut steps=search_bootstrap(Some(Reply::ok(body)));
    steps.push(step(AP,check_metadata,Reply::ok(metadata_body())));
    let expected=steps.len();let (session,mut control)=session(steps);
    let mut cancel:Cancellation=Box::pin(std::future::pending());
    let mut accounting=EventAccounting::new(expected,None);
    let result={let mut op=Box::pin(async {
        let root=native(&session,Action::Search("offline".into()),None,&mut cancel).await?;
        native(&session,Action::Open(0),Some(&root),&mut cancel).await
    });drive(op.as_mut(),&mut control,&mut accounting).await};
    drain(&mut control,&mut accounting);assert!(control.finish().await.is_ok());session.shutdown();
    assert_eq!(result.unwrap_or_else(|e|panic!("{}:{}",e.phase,e.kind)).tracks().len(),ROWS);assert_eq!(accounting.requests,expected);
}

#[tokio::test(flavor="current_thread",start_paused=true)]
async fn search_http_rejects_a_524289_byte_body_before_parsing() {
    use super::super::library_browser::{Action,native};
    let mut steps=bootstrap();steps.remove(0);
    steps.push(step(PATHFINDER_ORIGIN,check_discovery_search,
        Reply::response(StatusCode::OK,vec![Bytes::from(vec![b' ';512*1024+1])])));
    let expected=steps.len();let (session,mut control)=session(steps);
    let mut cancel:Cancellation=Box::pin(std::future::pending());
    let mut accounting=EventAccounting::new(expected,None);
    let result={let mut op=Box::pin(native(&session,Action::Search("offline".into()),None,&mut cancel));
        drive(op.as_mut(),&mut control,&mut accounting).await};
    drain(&mut control,&mut accounting);assert!(control.finish().await.is_ok());session.shutdown();
    assert!(matches!(result,Err(e) if e.kind==8));assert_eq!(accounting.requests,expected);
}

#[tokio::test(flavor="current_thread",start_paused=true)]
async fn large_artist_envelope_is_bounded_separately_and_discography_is_truncated() {
    use super::super::library_browser::{Action,native};
    use librespot_protocol::metadata::AlbumGroup;
    let artist=Artist {gid:Some(SpotifyId{id:1}.to_raw().to_vec()),name:Some("Artist".into()),
        album_group:vec![AlbumGroup {album:(1..=300).map(|id|librespot_protocol::metadata::Album {
            gid:Some(SpotifyId{id}.to_raw().to_vec()),name:Some("x".repeat(256)),..Default::default()
        }).collect(),..Default::default()}],..Default::default()};
    let envelope=discovery_extension(discovery_uri("artist"),ExtensionKind::ARTIST_V4,artist);
    assert!(envelope.len()>65_536 && envelope.len()<256*1024);
    let mut steps=search_bootstrap(Some(Reply::ok(discovery_search_body())));
    steps.push(step(AP,check_discovery_artist,Reply::ok(envelope)));
    let expected=steps.len();let (session,mut control)=session(steps);
    let mut cancel:Cancellation=Box::pin(std::future::pending());
    let mut accounting=EventAccounting::new(expected,None);
    let result={let mut op=Box::pin(async {
        let root=native(&session,Action::Search("offline".into()),None,&mut cancel).await?;
        let artists=native(&session,Action::Open(1),Some(&root),&mut cancel).await?;
        let artist=native(&session,Action::Open(0),Some(&artists),&mut cancel).await?;
        assert_eq!(artist.view().view,"artist");
        assert_eq!(artist.view().entries.len(),2);
        Ok::<_,Failure>(())
    });drive(op.as_mut(),&mut control,&mut accounting).await};
    drain(&mut control,&mut accounting);assert!(control.finish().await.is_ok());session.shutdown();
    assert!(result.is_ok());assert_eq!(accounting.requests,expected);
}

fn playlist_step<const FROM: usize>(tracks: usize, more: bool, revision: u8) -> Step {
    use librespot_protocol::playlist4_external::{Item, ListItems, SelectedListContent};
    let list = SelectedListContent {
        revision: Some(vec![revision]),
        contents: protobuf::MessageField::some(ListItems {
            pos: Some(FROM as i32),
            truncated: Some(more),
            items: (1..=ROWS).map(|n| Item {
                uri: Some(if n <= tracks {
                    uri((FROM + n) as u128)
                } else if n % 2 == 0 {
                    discovery_uri("episode")
                } else {
                    "spotify:local:Artist:Album:Track:120".into()
                }),
                ..Default::default()
            }).collect(),
            ..Default::default()
        }),
        ..Default::default()
    };
    step(AP, |req| check_discovery_playlist(req)
        && req.uri().query().is_some_and(|q| q.ends_with(&format!("&from={FROM}&length={ROWS}"))),
        Reply::ok(Bytes::from(list.write_to_bytes().unwrap())))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PlaylistCase { Dense, Gap, Repeat, Changed, Limit, Cancel, SkipLimit, SkipDeadline, RepeatOnce, RepeatTail }

async fn playlist_queue_case(case: PlaylistCase) {
    use super::super::{library_browser::{native, Action}, queue_provider::QueueContext};
    use PlaylistCase::*;
    let mut steps = search_bootstrap(Some(Reply::ok(discovery_search_body())));
    fn metadata<const FROM: usize, const COUNT: usize>() -> Step {
        step(AP, check_metadata_range::<FROM, COUNT>, Reply::ok(metadata_range(FROM, COUNT)))
    }
    if case == Repeat {
        steps.extend([playlist_step::<0>(0,true,1), playlist_step::<20>(0,true,1),
            playlist_step::<40>(ROWS,false,1)]);
        steps.push(metadata::<40, ROWS>());
    } else if case == RepeatTail {
        steps.extend([playlist_step::<0>(1,true,1), playlist_step::<20>(0,true,1), metadata::<0, 1>()]);
    } else if case == RepeatOnce {
        steps.extend([playlist_step::<0>(1,false,1), metadata::<0, 1>()]);
    } else {
        steps.extend([playlist_step::<0>(ROWS,true,1), metadata::<0, ROWS>()]);
    }
    match case {
        Dense => steps.extend([playlist_step::<20>(ROWS,false,1), metadata::<20, ROWS>()]),
        Repeat => steps.extend([playlist_step::<0>(0,true,1), playlist_step::<20>(0,true,1),
            playlist_step::<40>(ROWS,false,1), metadata::<40, ROWS>()]),
        RepeatTail => steps.extend([playlist_step::<40>(0,false,1),
            playlist_step::<0>(1,true,1), playlist_step::<20>(0,true,1), metadata::<0, 1>(),
            playlist_step::<40>(0,false,1)]),
        RepeatOnce => steps.extend([playlist_step::<0>(1,false,1), metadata::<0, 1>()]),
        SkipLimit | SkipDeadline => {
            steps.extend([playlist_step::<20>(1,true,1), playlist_step::<40>(0,true,1), metadata::<20, 1>()]);
            if case == SkipLimit {
                steps.extend([playlist_step::<60>(0,true,1), playlist_step::<80>(0,true,1),
                    playlist_step::<100>(0,true,1), playlist_step::<120>(0,true,1),
                    playlist_step::<140>(0,true,1), playlist_step::<160>(0,true,1)]);
            }
        }
        _ => {
            steps.extend([playlist_step::<20>(0,true,1), playlist_step::<40>(0,true,1)]);
            match case {
                Gap => steps.extend([playlist_step::<60>(0,true,1), playlist_step::<80>(ROWS,false,1), metadata::<80, ROWS>()]),
                Changed => steps.push(playlist_step::<60>(ROWS,false,2)),
                Limit => steps.extend([playlist_step::<60>(0,true,1), playlist_step::<80>(0,true,1),
                    playlist_step::<100>(0,true,1), playlist_step::<120>(0,true,1),
                    playlist_step::<140>(0,true,1), playlist_step::<160>(0,true,1)]),
                Cancel => {
                    let mut slow = playlist_step::<60>(0,true,1);
                    slow.reply = slow.reply.expect_cancel(HoldPoint::Headers);
                    steps.push(slow);
                }
                _ => unreachable!(),
            }
        }
    }
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let (send, receive) = oneshot::channel();
    let mut cancel: Cancellation = Box::pin(async move {
        receive.await.map_err(|_| std::io::Error::other("cancel dropped"))?;
        Ok(())
    });
    let hold = (case == Cancel).then_some((expected - 1, HoldPoint::Headers));
    let mut accounting = EventAccounting::new(expected, hold);
    let result = {
        let mut operation = Box::pin(async {
            let root = native(&session, Action::Search("offline".into()), None, &mut cancel).await?;
            let lists = native(&session, Action::Open(3), Some(&root), &mut cancel).await?;
            let mut browser = native(&session, Action::Open(0), Some(&lists), &mut cancel).await?;
            if case == Repeat {
                // The UI still stops after two raw pages and offers Next.
                assert!(browser.view().scanning && browser.tracks().is_empty());
                browser = native(&session, Action::Next, Some(&browser), &mut cancel).await?;
            }
            let offset = browser.offset();
            let count = if matches!(case, RepeatOnce | RepeatTail) { 1 } else { ROWS };
            assert_eq!(browser.tracks().len(), count);
            let original = QueueContext::library(&browser, browser.tracks())?;
            let mut context = original.clone();
            let repeat = matches!(case, Repeat | RepeatOnce | RepeatTail);
            let mut budget = super::super::queue_provider::FetchBudget::new();
            let mut batch = context.next_mode(&session, &[], repeat, &mut budget, &mut cancel).await;
            if matches!(case, SkipLimit | SkipDeadline | RepeatOnce | RepeatTail) {
                // Simulate preflight rejecting the only track, forcing another
                // provider fetch for the same step without a playback start.
                let single = batch?;
                assert_eq!(single.rows.len(), 1);
                assert!(single.more && !single.radio);
                if case == SkipDeadline {
                    tokio::time::advance(Duration::from_secs(30)).await;
                }
                batch = context.next_mode(&session, &[], repeat, &mut budget, &mut cancel).await;
            }
            if matches!(case, Dense | Gap) {
                let first = if case == Dense { 21 } else { 81 };
                assert!(original.row(&uri(first)).is_none());
                assert_eq!(context.row(&uri(first)).unwrap().title, format!("Offline track {first}"));
            }
            assert_eq!(browser.offset(), offset);
            assert_eq!(browser.tracks().len(), count);
            batch
        });
        if let Some((index, _)) = hold {
            tokio::time::timeout(WAIT_LIMIT, async {
                loop {
                    tokio::select! {biased;
                        event = control.next_event() => {
                            let event = event.unwrap();
                            let held = matches!(&event, Event::Held { step, .. } if *step == index);
                            count_event(event, &mut accounting);
                            if held {break;}
                        }
                        _ = operation.as_mut() => panic!("queue ended before sparse continuation"),
                    }
                }
            }).await.unwrap();
            send.send(()).unwrap();
        }
        drive(operation.as_mut(), &mut control, &mut accounting).await
    };
    if case == Cancel {
        tokio::time::timeout(WAIT_LIMIT, async {
            while !accounting.expected_disconnect_observed {
                count_event(control.next_event().await.unwrap(), &mut accounting);
            }
        }).await.unwrap();
    }
    drain(&mut control, &mut accounting);
    let finished = control.finish().await;
    session.shutdown();
    match result {
        Ok(batch) => {
            assert!(matches!(case, Dense | Gap | Repeat));
            assert!(!batch.radio);
            let offset = match case { Dense => 20, Gap => 80, Repeat => 40, _ => unreachable!() };
            assert_eq!(batch.rows.iter().map(|r| r.uri.clone()).collect::<Vec<_>>(),
                (1..=ROWS).map(|n| uri((offset + n) as u128)).collect::<Vec<_>>());
        }
        Err(e) => match case {
            Limit | SkipLimit => assert_eq!((e.phase, e.kind), ("queue_limit", 8)),
            RepeatOnce | RepeatTail => assert_eq!(e.phase, "track_unavailable"),
            SkipDeadline => assert_eq!((e.phase, e.kind), ("queue_provider", 4)),
            Changed => assert_eq!(e.phase, "library_changed"),
            Cancel => assert_eq!((e.phase, e.kind), ("queue_provider", 1)),
            _ => panic!("{case:?} failed at {} ({})", e.phase, e.kind),
        }
    }
    assert!(finished.is_ok(), "{case:?}: {finished:?}");
    assert_eq!(accounting.requests, expected);
}

#[tokio::test(start_paused = true)]
async fn sparse_playlist_queue_preserves_order_and_repeat() {
    for case in [PlaylistCase::Dense, PlaylistCase::Gap, PlaylistCase::Repeat] {
        playlist_queue_case(case).await;
    }
}

#[tokio::test(start_paused = true)]
async fn sparse_playlist_queue_honors_limits_revisions_and_cancellation() {
    for case in [PlaylistCase::Limit, PlaylistCase::Changed, PlaylistCase::Cancel] {
        playlist_queue_case(case).await;
    }
}


#[tokio::test(start_paused = true)]
async fn sparse_playlist_queue_shares_bounds_across_unavailable_tracks() {
    for case in [PlaylistCase::SkipLimit, PlaylistCase::SkipDeadline, PlaylistCase::RepeatOnce, PlaylistCase::RepeatTail] {
        playlist_queue_case(case).await;
    }
}

fn search_slot<const SLOT: usize>(request: &Request<Bytes>) -> bool {
    check_search_query(request, "offline", Some(SLOT))
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn search_remembers_a_working_slot_and_recovers_when_it_rotates() {
    use super::super::library_browser::{Action, BrowserCache, native_cached};
    let mut steps = bootstrap();
    steps.remove(0);
    let ok = || Reply::ok(discovery_search_body());
    let missing = || Reply::ok(Bytes::from_static(br#"{"errors":[{"message":"PersistedQueryNotFound"}]}"#));
    steps.extend([
        step(PATHFINDER_ORIGIN, search_slot::<0>, missing()),
        step(PATHFINDER_ORIGIN, search_slot::<1>, ok()),
        step(PATHFINDER_ORIGIN, |r| check_search_query(r, "different", Some(1)), ok()),
        step(PATHFINDER_ORIGIN, search_slot::<1>, Reply::response(StatusCode::NOT_FOUND, vec![])),
        step(PATHFINDER_ORIGIN, search_slot::<0>, missing()),
        step(PATHFINDER_ORIGIN, search_slot::<2>, ok()),
        step(PATHFINDER_ORIGIN, search_slot::<2>, ok()),
        // A malformed response to a fallback must not make that slot preferred.
        step(PATHFINDER_ORIGIN, search_slot::<0>, missing()),
        step(PATHFINDER_ORIGIN, search_slot::<1>, Reply::ok(Bytes::from_static(b"{}"))),
        step(PATHFINDER_ORIGIN, search_slot::<0>, ok()),
    ]);
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut accounting = EventAccounting::new(expected, None);
    let mut cache = BrowserCache::default();
    let result = {
        let mut operation = Box::pin(async {
            let mut cancel: Cancellation = Box::pin(std::future::pending());
            for query in ["offline", "different", "offline", "offline"] {
                let page = native_cached(&session, Action::Search(query.into()), None, &mut cancel, &mut cache).await?;
                assert_eq!(page.view().entries.len(), 4);
                assert_eq!(page.view().title, query);
            }
            session.set_session_id("another-session");
            let search = || Action::Search("offline".into());
            let malformed = native_cached(&session, search(), None, &mut cancel, &mut cache).await;
            assert!(matches!(malformed, Err(e) if e.kind == 3));
            native_cached(&session, search(), None, &mut cancel, &mut cache).await?;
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

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn search_throttle_blocks_rapid_repeats_without_sleeping_or_switching_slots() {
    use super::super::library_browser::{Action, BrowserCache, native, native_cached};
    let mut steps = bootstrap();
    steps.remove(0);
    let mut limited = Reply::response(StatusCode::TOO_MANY_REQUESTS, vec![]);
    limited.headers.insert("Retry-After", "15".parse().unwrap());
    steps.extend([
        step(PATHFINDER_ORIGIN, search_slot::<0>, Reply::response(StatusCode::PRECONDITION_FAILED, vec![])),
        step(PATHFINDER_ORIGIN, search_slot::<1>, Reply::ok(discovery_search_body())),
        step(PATHFINDER_ORIGIN, search_slot::<1>, limited),
        step(PATHFINDER_ORIGIN, search_slot::<1>, Reply::ok(discovery_search_body())),
    ]);
    let expected = steps.len();
    let (session, mut control) = session(steps);
    let mut accounting = EventAccounting::new(expected, None);
    let mut cancel: Cancellation = Box::pin(std::future::pending());
    let result = {
        let mut operation = Box::pin(async {
            let search = || Action::Search("offline".into());
            let mut cache = BrowserCache::default();
            native_cached(&session, search(), None, &mut cancel, &mut cache).await?;
            let start = tokio::time::Instant::now();
            assert!(native_cached(&session, search(), None, &mut cancel, &mut cache).await.is_err());
            // Even a separate browser shares this session's host cooldown.
            assert!(native(&session, search(), None, &mut cancel).await.is_err());
            for _ in 0..19 {
                assert!(native_cached(&session, search(), None, &mut cancel, &mut cache).await.is_err());
            }
            assert_eq!(start.elapsed(), Duration::ZERO);
            tokio::time::advance(Duration::from_secs(15)).await;
            native_cached(&session, search(), None, &mut cancel, &mut cache).await
        });
        drive(operation.as_mut(), &mut control, &mut accounting).await
    };
    drain(&mut control, &mut accounting);
    assert!(control.finish().await.is_ok());
    session.shutdown();
    assert_eq!(accounting.requests, expected);
    assert!(result.is_ok());
}
