// Session-owned, memory-only caches. No credentials, raw bodies or diagnostics.
const OWNER_CACHE: usize = 64;
const OWNER_LOOKUPS: usize = 8;
// Normal scans use 20 calls for albums or 25 for playlists, plus the
// separately bounded optional owner lookups. Empty pages still cost a call.
const FILTER_REQUESTS: u8 = 64;
const SCAN_TTL: Duration = Duration::from_secs(600);
#[derive(Default)]
pub struct BrowserCache {
    session: String,
    // Index into SEARCH_HASHES only. Never cache search terms or replies.
    search_slot: usize,
    owners: std::collections::VecDeque<(String, String)>,
    scans: Vec<(FilterRoot, tokio::time::Instant, Frame, Frame)>,
}
impl BrowserCache {
    #[cfg(all(test, feature = "offline-native-catalog-test"))]
    pub(crate) fn is_empty(&self) -> bool {
        self.scans.is_empty() && self.owners.is_empty() && self.search_slot == 0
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
        self.expire();
    }
    pub fn expire(&mut self) {
        if !self.scans.is_empty() {
            let now = tokio::time::Instant::now();
            self.scans.retain(|(_, at, _, _)| now.duration_since(*at) < SCAN_TTL);
        }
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
    // Reuse one buffer for both fields across the scan. Only the visible
    // page needs owned display strings.
    let mut scratch = String::with_capacity(128);
    filter.indices = filter.scan.iter().enumerate()
        .filter(|(_, row)| filter_match_folded(&row.title, &row.artist, &folded, &mut scratch))
        .map(|(index, _)| index)
        .take(200)
        .collect();
    // An empty result has no page or playback selection to keep alive.
    if filter.indices.is_empty() {
        filter.scan = Arc::default();
        filter.tail = None;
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
    // Each query owns its positions. Pages, the cache and Liked queues
    // share the original rows in collection order.
    indices: Vec<usize>,
    scan: Arc<Vec<CatalogRow>>,
    tail: Option<super::paging::Pager>,
}
pub fn valid_filter_query(query: &str) -> bool {
    !query.trim().is_empty() && query.len() <= 96 && !query.chars().any(char::is_control)
}
#[cfg(test)]
fn filter_match(title: &str, artist: &str, query: &str) -> bool {
    filter_match_folded(title, artist, &query.to_ascii_lowercase(), &mut String::new())
}
fn filter_match_folded(title: &str, artist: &str, query: &str, scratch: &mut String) -> bool {
    [title, artist].into_iter().any(|field| {
        if field.len() < query.len() {
            return false;
        }
        scratch.clear();
        scratch.push_str(field);
        scratch.make_ascii_lowercase();
        scratch.contains(query)
    })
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
    let length = filter.indices.len();
    if start > length {
        return Err(changed());
    }
    frame.rows = filter.indices.iter().skip(start).take(ROWS)
        .map(|i| entry(&filter.scan[*i]))
        .collect();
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
            filter.scan.clone(),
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
    cache: &mut BrowserCache,
) -> Result<Browser> {
    if !valid_filter_query(&query) {
        return Err(fail(3));
    }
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
            scan: Arc::new(Vec::new()),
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
            filter.scan = Arc::new(liked);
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
                        seen.insert(Cow::Owned(cursor.token.clone()));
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
                if !saved_parent {
                    let take = (ROWS - parent.rows.len()).min(rows.len());
                    parent.rows.extend(rows.iter().take(take).cloned());
                    parent.next = cursor.clone();
                    parent.next.pending = rows.iter().skip(take).cloned().collect();
                    if root == FilterRoot::Playlists {
                        // A folder gap can leave part of this batch for Next.
                        // Owner names belong only to filtered results.
                        for row in parent.rows.iter_mut().chain(&mut parent.next.pending) {
                            row.artist = String::new();
                        }
                    }
                    saved_parent = parent.rows.len() == ROWS || cursor.terminal;
                }
                // Move validated fields into the snapshot. Private owner IDs
                // are never needed to display or open a filtered result.
                matches.extend(rows.into_iter().map(|row| CatalogRow {
                    uri: row.uri,
                    title: row.title,
                    artist: row.artist,
                    art: row.art,
                    duration_ms: row.duration_ms,
                }));
                tokio::task::yield_now().await;
            }
            filter.scan = Arc::new(matches);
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
        let (kind, entity) = match root {
            FilterRoot::Albums => (Kind::Albums, "album"),
            FilterRoot::Playlists => (Kind::Playlists, "playlist"),
            FilterRoot::Liked => (Kind::Liked, "track"),
        };
        let parent = Frame::new(kind, String::new(), "Root".into());
        let mut current = Frame::new(Kind::Filter, String::new(), "QUERY".into());
        let scan = (1..=count)
            .map(|n| CatalogRow {
                uri: format!(
                    "spotify:{entity}:{}",
                    SpotifyId { id: n as u128 }.to_base62().unwrap()
                ),
                title: "Match".into(),
                artist: "Artist".into(),
                duration_ms: None,
                art: Default::default(),
            })
            .collect();
        current.filter = Some(Filter {
            root,
            indices: (0..count.min(200)).collect(),
            scan: Arc::new(scan),
            tail: (root == FilterRoot::Liked).then(super::super::paging::Pager::terminal_fixture),
        });
        ok(filter_page(&mut current));
        Browser {
            username: Zeroizing::new("synthetic".into()),
            parents: vec![parent],
            current,
        }
    }
    #[test]
    fn cached_container_queries_share_the_scan_and_preserve_independent_pages() {
        for root in [FilterRoot::Albums, FilterRoot::Playlists] {
            let scan = container(root, 500);
            let search = |q| ok(matched_browser(
                scan.current.clone(), scan.parents[0].clone(), "synthetic", q,
            ));
            let first = search("artIST");
            let filter = first.current.filter.as_ref().unwrap();
            assert_eq!(filter.indices.len(), 200);
            assert!(Arc::ptr_eq(&filter.scan, &scan.current.filter.as_ref().unwrap().scan));
            let misses = search("absent");
            assert!(misses.view().entries.is_empty());
            assert!(!misses.has_more());
            let (mut next, _) = ok(prepare("synthetic", Action::Next, Some(&first)));
            ok(filter_page(&mut next.current));
            assert_eq!(first.offset(), 0);
            assert_eq!(next.offset(), 20);
            assert_eq!(next.current.rows.len(), 20);
            assert_eq!(next.current.rows[0].uri, filter.scan[20].uri);
            assert!(Arc::ptr_eq(&filter.scan, &next.current.filter.as_ref().unwrap().scan));
            assert_ne!(first.current.rows[0].uri, next.current.rows[0].uri);
            assert!(ok(next.filtered_liked(0)).is_none());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn idle_expiry_releases_only_unused_scans_and_preserves_active_queues() {
        use tokio::time::{Instant, advance};
        let mut cache = BrowserCache::default();
        let mut add = |root: FilterRoot| {
            let mut browser = container(root, root.bound());
            let rows = Arc::downgrade(&browser.current.filter.as_ref().unwrap().scan);
            let parent = browser.parents.pop().unwrap();
            cache.scans.push((root, Instant::now(), browser.current.clone(), parent));
            (rows, browser.current)
        };
        let (unused, albums) = add(FilterRoot::Albums);
        let empty = ok(matched_browser(
            albums, Frame::new(Kind::Albums, String::new(), String::new()), "synthetic", "absent",
        ));
        advance(Duration::from_secs(1)).await;
        let (active, liked) = add(FilterRoot::Liked);
        let browser = ok(matched_browser(
            liked, Frame::new(Kind::Liked, String::new(), String::new()), "synthetic", "Artist",
        ));
        advance(SCAN_TTL - Duration::from_secs(1)).await;
        cache.expire();
        assert!(unused.upgrade().is_none());
        assert!(empty.view().entries.is_empty());
        assert_eq!(cache.scans.len(), 1);
        advance(Duration::from_secs(1)).await;
        cache.expire();
        assert!(cache.scans.is_empty());
        let (queue, _, position) = ok(browser.filtered_liked(3)).unwrap();
        assert_eq!(position, 3);
        assert_eq!(browser.tracks()[3].uri, queue[position].uri);
        drop(browser);
        assert!(active.upgrade().is_some());
        drop(queue);
        assert!(active.upgrade().is_none());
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
        let mut cache = BrowserCache::default();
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
        let mut cache = BrowserCache::default();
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
