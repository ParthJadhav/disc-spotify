// Collection-local filtering. Completed results page in memory; no catalogue search.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterRoot {
    Liked,
    Albums,
    Playlists,
}
impl FilterRoot {
    fn bound(self) -> usize {
        if self == Self::Liked { 2000 } else { 500 }
    }
}
#[derive(Clone)]
struct Filter {
    root: FilterRoot,
    // Liked indices point into one shared, bounded collection snapshot. Queue
    // copies share it, rather than duplicating 2,000 strings on every page.
    indices: Vec<usize>,
    liked: Arc<Vec<CatalogRow>>,
    tail: Option<super::paging::Pager>,
}
pub fn valid_filter_query(query: &str) -> bool {
    !query.trim().is_empty() && query.len() <= 96 && !query.chars().any(char::is_control)
}
fn filter_match(title: &str, artist: &str, query: &str) -> bool {
    let query = query.to_ascii_lowercase();
    title.to_ascii_lowercase().contains(&query) || artist.to_ascii_lowercase().contains(&query)
}
fn entry(row: &CatalogRow) -> Entry {
    Entry {
        art: row.art,
        uri: row.uri.clone(),
        title: row.title.clone(),
        artist: row.artist.clone(),
        duration_ms: row.duration_ms,
    }
}
fn filter_page(frame: &mut Frame) -> Result<()> {
    let filter = frame.filter.as_ref().ok_or_else(|| fail(9))?;
    let start = frame.page * ROWS;
    let length = if filter.root == FilterRoot::Liked {
        filter.indices.len()
    } else {
        frame.inline.as_ref().ok_or_else(|| fail(9))?.len()
    };
    if start > length {
        return Err(changed());
    }
    frame.rows = if filter.root == FilterRoot::Liked {
        filter
            .indices
            .iter()
            .skip(start)
            .take(ROWS)
            .map(|i| entry(&filter.liked[*i]))
            .collect()
    } else {
        frame
            .inline
            .as_ref()
            .unwrap()
            .iter()
            .skip(start)
            .take(ROWS)
            .cloned()
            .collect()
    };
    frame.next.offset = (start + frame.rows.len()) as u32;
    frame.next.terminal = frame.next.offset as usize == length;
    Ok(())
}
impl Browser {
    pub fn liked_root(&self) -> Option<super::paging::Pager> {
        self.current.liked_root.clone()
    }
    // A selection is mapped to its original position, then seeds the ordinary
    // Liked queue with following collection rows, never the following matches.
    pub fn filtered_liked(
        &self,
        index: u8,
    ) -> Result<Option<(Arc<Vec<CatalogRow>>, super::paging::Pager, usize)>> {
        let Some(filter) = self
            .current
            .filter
            .as_ref()
            .filter(|f| f.root == FilterRoot::Liked)
        else {
            return Ok(None);
        };
        let position = *filter
            .indices
            .get(self.current.page * ROWS + index as usize)
            .ok_or_else(|| fail(9))?;
        Ok(Some((
            filter.liked.clone(),
            filter
                .tail
                .as_ref()
                .ok_or_else(|| fail(9))?
                .queue_snapshot(),
            position,
        )))
    }
}
async fn owner_name(session: &Session, username: &str, owner: &str) -> Result<String> {
    if owner.is_empty() {
        return Ok(String::new());
    }
    if owner.len() > 256 || owner.chars().any(char::is_control) {
        return Err(fail(3));
    }
    session_matches(session, username)?;
    let raw = session
        .spclient()
        .base_url()
        .await
        .map_err(|e| Failure::core("library_browser", e))?;
    let mut url = base(&raw, "library_browser")?;
    url.path_segments_mut()
        .map_err(|_| fail(3))?
        .clear()
        .extend(["user-profile-view", "v3", "profile", owner]);
    url.query_pairs_mut()
        .append_pair("playlist_limit", "0")
        .append_pair("artist_limit", "0");
    let mut attempted = false;
    let mut status = 0;
    let body = tokio::time::timeout(
        Duration::from_secs(10),
        request_media(
            session,
            url,
            None,
            RequestMedia::Json,
            "library_browser",
            &mut attempted,
            &mut status,
        ),
    )
    .await
    .map_err(|_| fail(4))??;
    let value: serde_json::Value = serde_json::from_slice(&body).map_err(|_| fail(3))?;
    let name = value
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| fail(3))?;
    session_matches(session, username)?;
    Ok(text(name, 96))
}
async fn native_filter(
    session: &Session,
    username: &str,
    root: FilterRoot,
    query: String,
    prior: Option<&Browser>,
    cancel: &mut Cancellation,
) -> Result<Browser> {
    if !valid_filter_query(&query) {
        return Err(fail(3));
    }
    let operation = async {
        let mut frame = Frame::new(Kind::Filter, String::new(), query.clone());
        let mut filter = Filter {
            root,
            indices: Vec::new(),
            liked: Arc::new(Vec::new()),
            tail: None,
        };
        let mut parent;
        if root == FilterRoot::Liked {
            let mut never: Cancellation = Box::pin(std::future::pending());
            let first = super::paging::native(
                session,
                super::paging::Root::Collection,
                "0".repeat(32),
                1,
                None,
                None,
                0,
                &mut never,
            )
            .await?;
            parent = Frame::new(Kind::Liked, String::new(), "Liked Songs".into());
            parent.rows = first.rows.iter().map(entry).collect();
            parent.next.offset = first.rows.len() as u32;
            parent.next.terminal = !first.has_more;
            parent.liked_root = Some(first.pager.queue_snapshot());
            let mut window = first;
            let mut liked = Vec::new();
            loop {
                for row in window.rows {
                    if liked.len() == root.bound() {
                        break;
                    }
                    if filter.indices.len() < 200 && filter_match(&row.title, &row.artist, &query) {
                        filter.indices.push(liked.len());
                    }
                    liked.push(row);
                }
                if liked.len() == root.bound() || !window.has_more {
                    filter.tail = Some(window.pager.queue_snapshot());
                    break;
                }
                window = window.pager.queue_next(session, &mut never).await?;
            }
            filter.liked = Arc::new(liked);
        } else {
            let kind = if root == FilterRoot::Albums {
                Kind::Albums
            } else {
                Kind::Playlists
            };
            parent = Frame::new(
                kind,
                String::new(),
                if root == FilterRoot::Albums {
                    "Albums"
                } else {
                    "Playlists"
                }
                .into(),
            );
            let mut cursor = Cursor::default();
            let mut seen = HashSet::new();
            let mut scanned = 0;
            let mut scans = 0;
            let mut matches = Vec::new();
            let mut saved_parent = false;
            let mut owners = HashMap::new();
            while scanned < root.bound() && !cursor.terminal {
                if scans == root.bound() {
                    return Err(limit());
                }
                scans += 1;
                let remaining = root.bound() - scanned;
                let mut rows = if root == FilterRoot::Albums {
                    let request = PageRequest {
                        username: username.into(),
                        set: "collection".into(),
                        pagination_token: cursor.token.clone(),
                        limit: remaining.min(50) as i32,
                        ..Default::default()
                    }
                    .write_to_bytes()
                    .map_err(|_| fail(3))?;
                    let body = fetch(
                        session,
                        username,
                        Target::Collection,
                        Some(request),
                        &mut Budget { used: 0 },
                    )
                    .await?;
                    let count = decode::<PageResponse>(&body)?.items.len();
                    // Even removed/non-album items consume the scan allowance.
                    if count > remaining.min(50) {
                        return Err(limit());
                    }
                    scanned += count;
                    let rows = collection_page(&body, &mut cursor, &seen)?;
                    if !cursor.token.is_empty() {
                        seen.insert(cursor.token.clone());
                    }
                    rows
                } else {
                    let before = cursor.offset;
                    let body = fetch(
                        session,
                        username,
                        Target::Rootlist(cursor.offset, remaining.min(ROWS)),
                        None,
                        &mut Budget { used: 0 },
                    )
                    .await?;
                    let rows = list_page(&body, &mut cursor, true)?;
                    let count = (cursor.offset - before) as usize;
                    if count > remaining.min(ROWS) {
                        return Err(limit());
                    }
                    scanned += count;
                    rows
                };
                for chunk in rows.chunks_mut(ROWS) {
                    if root == FilterRoot::Albums && !chunk.is_empty() {
                        let uris = unique(chunk);
                        let body = fetch(
                            session,
                            username,
                            Target::Metadata,
                            Some(album_request(&uris)?),
                            &mut Budget { used: 0 },
                        )
                        .await?;
                        let metadata = albums_from_metadata(&body, &uris)?;
                        for row in chunk.iter_mut() {
                            let album = metadata.get(&row.uri).ok_or_else(|| fail(9))?;
                            row.title = title(album.name.as_deref().unwrap_or_default(), "Album");
                            row.artist = text(
                                album
                                    .artist
                                    .first()
                                    .and_then(|a| a.name.as_deref())
                                    .unwrap_or_default(),
                                96,
                            );
                            row.art =
                                super::artwork::ImagePair::from_group(album.cover_group.as_ref());
                        }
                    } else if root == FilterRoot::Playlists {
                        for row in chunk.iter_mut() {
                            let owner = row.artist.clone();
                            row.artist = if let Some(name) = owners.get(&owner) {
                                String::clone(name)
                            } else {
                                let name = owner_name(session, username, &owner).await?;
                                if owners.len() == 64 {
                                    owners.clear();
                                }
                                owners.insert(owner, name.clone());
                                name
                            };
                        }
                    }
                    for row in chunk.iter() {
                        if matches.len() < 200 && filter_match(&row.title, &row.artist, &query) {
                            matches.push(row.clone());
                        }
                    }
                }
                if !saved_parent {
                    let take = (ROWS - parent.rows.len()).min(rows.len());
                    parent.rows.extend(rows.iter().take(take).cloned());
                    parent.next = cursor.clone();
                    parent.next.pending = rows.into_iter().skip(take).collect();
                    saved_parent = parent.rows.len() == ROWS || cursor.terminal;
                }
                tokio::task::yield_now().await;
            }
            // The back window is a real normal root page, including its cursor;
            // prefer the user's current root snapshot whenever one is available.
            if let Some(previous) =
                prior.filter(|b| b.username.as_str() == username && b.current.kind == kind)
            {
                parent = previous.current.clone();
            }

            frame.inline = Some(matches);
        }
        frame.filter = Some(filter);
        filter_page(&mut frame)?;
        session_matches(session, username)?;
        Ok(Browser {
            username: Zeroizing::new(username.to_owned()),
            parents: vec![parent],
            current: frame,
        })
    };
    tokio::select! {biased;
        _=cancel.as_mut()=>Err(fail(1)),
        result=tokio::time::timeout(Duration::from_secs(30),operation)=>result.map_err(|_|fail(4))?,
    }
}

#[cfg(test)]
mod filter_tests {
    use super::*;
    fn ok<T>(value: Result<T>) -> T {
        value.unwrap_or_else(|_| panic!("filter fixture failed"))
    }
    fn container(root: FilterRoot, count: usize) -> Browser {
        let kind = if root == FilterRoot::Albums {
            Kind::Albums
        } else {
            Kind::Playlists
        };
        let entity = if root == FilterRoot::Albums {
            "album"
        } else {
            "playlist"
        };
        let parent = Frame::new(kind, String::new(), "Root".into());
        let mut current = Frame::new(Kind::Filter, String::new(), "QUERY".into());
        current.filter = Some(Filter {
            root,
            indices: Vec::new(),
            liked: Arc::new(Vec::new()),
            tail: None,
        });
        current.inline = Some(
            (1..=count)
                .map(|n| Entry {
                    uri: format!(
                        "spotify:{entity}:{}",
                        SpotifyId { id: n as u128 }.to_base62().unwrap()
                    ),
                    title: "Match".into(),
                    artist: "Artist".into(),
                    duration_ms: None,
                    art: Default::default(),
                })
                .collect(),
        );
        ok(filter_page(&mut current));
        Browser {
            username: Zeroizing::new("synthetic".into()),
            parents: vec![parent],
            current,
        }
    }
    #[test]
    fn v85_ascii_matching_query_bytes_and_non_ascii_exactness() {
        assert!(filter_match("Waterfall", "Artist", "WATER"));
        assert!(filter_match("Title", "The OWNER", "owner"));
        assert!(filter_match("Été", "Artist", "ÉT"));
        assert!(!filter_match("Été", "Artist", "ét"));
        for q in ["", " \t", "a\n", "a\u{7f}", &"a".repeat(97)] {
            assert!(!valid_filter_query(q));
        }
        assert!(valid_filter_query(&"é".repeat(48)));
        assert_eq!(FilterRoot::Liked.bound(), 2000);
        assert_eq!(FilterRoot::Albums.bound(), 500);
        assert_eq!(FilterRoot::Playlists.bound(), 500);
    }
    #[test]
    fn v85_container_pages_empty_open_and_two_level_cached_back() {
        for root in [FilterRoot::Albums, FilterRoot::Playlists] {
            let first = container(root, 41);
            assert_eq!(first.view().filter_root, Some(root));
            assert!(first.view().is_container());
            assert_eq!(first.view().entries.len(), 20);
            assert!(first.tracks().is_empty());
            let (mut next, _) = ok(prepare("synthetic", Action::Next, Some(&first)));
            ok(filter_page(&mut next.current));
            assert_eq!(next.offset(), 20);
            let (mut last, _) = ok(prepare("synthetic", Action::Next, Some(&next)));
            ok(filter_page(&mut last.current));
            assert_eq!(last.view().entries.len(), 1);
            assert!(!last.has_more());
            let (mut previous, _) = ok(prepare("synthetic", Action::Previous, Some(&last)));
            ok(filter_page(&mut previous.current));
            assert_eq!(previous.offset(), 20);
            let (opened, load) = ok(prepare("synthetic", Action::Open(0), Some(&previous)));
            assert!(load);
            assert_eq!(
                opened.view().view,
                if root == FilterRoot::Albums {
                    "album"
                } else {
                    "playlist"
                }
            );
            let (back, load) = ok(prepare("synthetic", Action::Back, Some(&opened)));
            assert!(!load);
            assert_eq!(back.offset(), 20);
            assert_eq!(back.view().view, "filter");
            let (back, load) = ok(prepare("synthetic", Action::Back, Some(&back)));
            assert!(!load);
            assert_eq!(
                back.view().view,
                if root == FilterRoot::Albums {
                    "albums"
                } else {
                    "playlists"
                }
            );
            let empty = container(root, 0);
            assert!(empty.view().entries.is_empty());
            assert!(!empty.view().scanning);
            assert!(!empty.has_more());
        }
    }
}
