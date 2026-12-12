// Session-owned, memory-only caches. No credentials, raw bodies or diagnostics.
const OWNER_CACHE: usize = 64;
const OWNER_LOOKUPS: usize = 8;
// Normal scans use 20 calls for albums or 25 for playlists, plus the
// separately bounded optional owner lookups. Empty pages still cost a call.
const FILTER_REQUESTS: u8 = 64;
const SCAN_TTL: Duration = Duration::from_secs(600);
#[derive(Default)]
pub struct FilterCache {
    session: String,
    owners: std::collections::VecDeque<(String, String)>,
    scans: Vec<(FilterRoot, tokio::time::Instant, Frame, Frame)>,
}
impl FilterCache {
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.scans.is_empty() && self.owners.is_empty()
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// Drop one root's cached scan (e.g. Liked after a save/unsave on this DISC), keeping owners and other roots.
    pub fn forget(&mut self, root: FilterRoot) {
        self.scans.retain(|(r, _, _, _)| *r != root);
    }
    fn bind(&mut self, session: &Session) {
        let id = session.session_id();
        if self.session != id || session.is_invalid() {
            self.clear();
            self.session = id;
        }
        self.scans.retain(|(_, at, _, _)| at.elapsed() < SCAN_TTL);
    }
    fn owner(&mut self, owner: &str) -> Option<String> {
        let index = self.owners.iter().position(|(key, _)| key == owner)?;
        let pair = self.owners.remove(index).unwrap();
        let name = pair.1.clone();
        self.owners.push_back(pair);
        Some(name)
    }
    fn remember_owner(&mut self, owner: String, name: String) {
        self.owners.retain(|(key, _)| *key != owner);
        if self.owners.len() == OWNER_CACHE {
            self.owners.pop_front();
        }
        self.owners.push_back((owner, name));
    }
}
fn root_parent(prior: Option<&Browser>, username: &str, root: FilterRoot) -> Option<Frame> {
    let previous = prior.filter(|b| b.username.as_str() == username)?;
    if previous
        .current
        .filter
        .as_ref()
        .is_some_and(|f| f.root == root)
    {
        return previous.parents.first().cloned();
    }
    let kind = match root {
        FilterRoot::Liked => Kind::Liked,
        FilterRoot::Albums => Kind::Albums,
        FilterRoot::Playlists => Kind::Playlists,
    };
    (previous.current.kind == kind).then(|| previous.current.clone())
}
fn matched_browser(
    mut frame: Frame,
    parent: Frame,
    username: &str,
    query: &str,
) -> Result<Browser> {
    frame.title = query.to_owned();
    let folded = query.to_ascii_lowercase();
    let filter = frame.filter.as_mut().ok_or_else(|| fail(9))?;
    if filter.root == FilterRoot::Liked {
        filter.indices = filter
            .liked
            .iter()
            .enumerate()
            .filter(|(_, row)| filter_match_folded(&row.title, &row.artist, &folded))
            .map(|(index, _)| index)
            .take(200)
            .collect();
    } else {
        frame.inline = Some(
            frame
                .inline
                .take()
                .ok_or_else(|| fail(9))?
                .into_iter()
                .filter(|row| filter_match_folded(&row.title, &row.artist, &folded))
                .take(200)
                .collect(),
        );
    }
    filter_page(&mut frame)?;
    Ok(Browser {
        username: Zeroizing::new(username.to_owned()),
        parents: vec![parent],
        current: frame,
    })
}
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
#[cfg(test)]
fn filter_match(title: &str, artist: &str, query: &str) -> bool {
    filter_match_folded(title, artist, &query.to_ascii_lowercase())
}
fn filter_match_folded(title: &str, artist: &str, query: &str) -> bool {
    title.to_ascii_lowercase().contains(query) || artist.to_ascii_lowercase().contains(query)
}
fn entry(row: &CatalogRow) -> Entry {
    Entry {
        owner: String::new(),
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
async fn owner_batch<F,Fut,T>(owners:Vec<String>,lookup:F)->[Option<T>;4]
where F:Fn(String)->Fut,Fut:std::future::Future<Output=T> {
    let lookup=&lookup;
    let one=|owner:Option<String>|async move {if let Some(owner)=owner {Some(lookup(owner).await)}else{None}};
    let mut owners=owners.into_iter();
    let (a,b,c,d)=tokio::join!(one(owners.next()),one(owners.next()),one(owners.next()),one(owners.next()));
    [a,b,c,d]
}
async fn owner_name(session: &Session, username: &str, owner: &str) -> Result<String> {
    if owner.is_empty() {
        return Ok(String::new());
    }
    if owner.len() > 256 || owner.chars().any(char::is_control) {
        return Err(fail(3));
    }
    session_matches(session, username)?;
    // The in-memory HTTP fixture deliberately rejects concurrent connections.
    // Keep that transport's lane serial; owner_batch has its own concurrency test.
    #[cfg(feature="offline-native-catalog-test")]
    static FIXTURE_PROFILE_LANE:tokio::sync::Mutex<()>=tokio::sync::Mutex::const_new(());
    #[cfg(feature="offline-native-catalog-test")]
    let _fixture_lane=FIXTURE_PROFILE_LANE.lock().await;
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
        Duration::from_secs(1),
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
    cache: &mut FilterCache,
) -> Result<Browser> {
    if !valid_filter_query(&query) {
        return Err(fail(3));
    }
    cache.bind(session);
    if let Some((_, _, frame, parent)) = cache.scans.iter().find(|(r, _, _, _)| *r == root) {
        return tokio::select! { biased;
            _ = cancel.as_mut() => Err(fail(1)),
            result = async {
                session_matches(session, username)?;
                matched_browser(frame.clone(), root_parent(prior, username, root).unwrap_or_else(|| parent.clone()), username, &query)
            } => result,
        };
    }
    let operation = async {
        let mut frame = Frame::new(Kind::Filter, String::new(), String::new());
        let mut filter = Filter {
            root,
            indices: Vec::new(),
            liked: Arc::new(Vec::new()),
            tail: None,
        };
        let mut parent;
        if root == FilterRoot::Liked {
            let mut never: Cancellation = Box::pin(std::future::pending());
            let (liked, first, tail) =
                super::paging::filter_liked_scan(session, &mut never).await.map_err(|error| {
                    if error.phase == "catalog_page_limit" { limit() } else { error }
                })?;
            parent = Frame::new(Kind::Liked, String::new(), "Liked Songs".into());
            parent.rows = liked.iter().take(ROWS).map(entry).collect();
            parent.next.offset = parent.rows.len() as u32;
            parent.next.terminal = !first.queue_has_more();
            parent.liked_root = Some(first);
            filter.tail = Some(tail);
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
            let mut budget = Budget { remaining: FILTER_REQUESTS };
            let mut matches = Vec::with_capacity(root.bound());
            let mut saved_parent = false;
            let mut owner_lookups = 0;
            while scanned < root.bound() && !cursor.terminal {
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
                        &mut budget,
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
                        &mut budget,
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
                for chunk in rows.chunks_mut(if root == FilterRoot::Albums { 50 } else { ROWS }) {
                    if root == FilterRoot::Albums && !chunk.is_empty() {
                        let uris = unique(chunk);
                        let body = fetch(
                            session,
                            username,
                            Target::Metadata,
                            Some(album_request(&uris)?),
                            &mut budget,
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
                        // Check the cache first, deduplicate owners within each batch,
                        // and never have more than four optional profile requests in flight.
                        for batch in chunk.chunks_mut(4) {
                            let mut pending = Vec::new();
                            for row in batch.iter_mut() {
                                let owner = std::mem::take(&mut row.owner);
                                if let Some(name) = cache.owner(&owner) { row.artist = name; }
                                else if !owner.is_empty() && (owner_lookups < OWNER_LOOKUPS || pending.contains(&owner)) {
                                    row.artist.clear();
                                    if !pending.contains(&owner) {
                                        owner_lookups += 1;
                                        pending.push(owner.clone());
                                    }
                                    row.owner = owner;
                                } else { row.artist.clear(); }
                            }
                            let lookup = |owner:String| async move {
                                let name = tokio::time::timeout(Duration::from_secs(1), owner_name(session, username, &owner))
                                    .await.ok().and_then(Result::ok).unwrap_or_default();
                                (owner,name)
                            };
                            let results=owner_batch(pending,lookup).await;
                            session_matches(session, username)?;
                            for (owner, name) in results.into_iter().flatten() {
                                cache.remember_owner(owner, name);
                            }
                            for row in batch {
                                if !row.owner.is_empty() {
                                    row.artist = cache.owner(&row.owner).unwrap_or_default();
                                    row.owner.clear();
                                }
                            }
                        }
                    }
                }
                if saved_parent {
                    // Later pages have no parent snapshot to retain. Move their
                    // strings instead of cloning every scanned row.
                    matches.extend(rows);
                } else {
                    matches.extend(rows.iter().cloned());
                    let take = (ROWS - parent.rows.len()).min(rows.len());
                    parent.rows.extend(rows.iter().take(take).cloned());
                    if root == FilterRoot::Playlists {
                        for row in &mut parent.rows {
                            row.artist.clear();
                        }
                    }
                    parent.next = cursor.clone();
                    parent.next.pending = rows.into_iter().skip(take).collect();
                    saved_parent = parent.rows.len() == ROWS || cursor.terminal;
                }
                tokio::task::yield_now().await;
            }
            frame.inline = Some(matches);
        }
        frame.filter = Some(filter);
        session_matches(session, username)?;
        // Publish only complete scans. Each root has one snapshot, shared with
        // liked queues; cancellation/errors never leave a partial scan cached.
        cache.scans.retain(|(r, _, _, _)| *r != root);
        cache.scans.push((
            root,
            tokio::time::Instant::now(),
            frame.clone(),
            parent.clone(),
        ));
        parent = root_parent(prior, username, root).unwrap_or(parent);
        matched_browser(frame, parent, username, &query)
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
                    owner: String::new(),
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
    #[tokio::test]
    async fn four_owner_lookups_make_progress_concurrently() {
        let active=std::cell::Cell::new(0);
        let gate=tokio::sync::Notify::new();
        let gate=&gate;let active=&active;
        let lookups=owner_batch((0..4).map(|n|n.to_string()).collect(),|owner|async move {
            let wait=gate.notified();tokio::pin!(wait);wait.as_mut().enable();
            active.set(active.get()+1);
            if active.get()==4 {gate.notify_waiters();}
            wait.await;owner
        });
        let values=tokio::time::timeout(Duration::from_secs(1),lookups).await.unwrap();
        assert_eq!(active.get(),4);
        assert_eq!(values,[Some("0".into()),Some("1".into()),Some("2".into()),Some("3".into())]);
    }
    #[test]
    fn v85_owner_lru_evicts_only_oldest_and_refilter_keeps_original_parent() {
        let mut cache = FilterCache::default();
        for n in 0..64 {
            cache.remember_owner(n.to_string(), n.to_string());
        }
        assert_eq!(cache.owner("0").as_deref(), Some("0"));
        cache.remember_owner("64".into(), String::new());
        assert!(cache.owner("1").is_none());
        assert_eq!(cache.owner("0").as_deref(), Some("0"));
        assert_eq!(cache.owner("64"), Some(String::new()));
        assert_eq!(cache.owners.len(), 64);
        cache.clear();
        assert!(cache.owners.is_empty());
        for root in [FilterRoot::Liked, FilterRoot::Albums, FilterRoot::Playlists] {
            let mut first = container(root, 0);
            first.parents[0].page = 3;
            let parent = root_parent(Some(&first), "synthetic", root).unwrap();
            assert_eq!(parent.page, 3);
            let second = ok(matched_browser(
                first.current.clone(),
                parent,
                "synthetic",
                "new",
            ));
            let (back, load) = ok(prepare("synthetic", Action::Back, Some(&second)));
            assert!(!load);
            assert_eq!(back.current.page, 3);
        }
    }
    #[test]
    fn v85_forget_drops_only_that_roots_scan() {
        let mut cache = FilterCache::default();
        let albums = container(FilterRoot::Albums, 41);
        let now = tokio::time::Instant::now();
        for root in [FilterRoot::Liked, FilterRoot::Albums] {
            cache.scans.push((root, now, albums.current.clone(), albums.current.clone()));
        }
        cache.forget(FilterRoot::Liked);
        assert_eq!(cache.scans.len(), 1);
        assert!(cache.scans.iter().all(|(r, _, _, _)| *r == FilterRoot::Albums));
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
