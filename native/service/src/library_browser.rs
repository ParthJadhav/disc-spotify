//! Bounded native library and discovery browser. Private cursors/URIs never enter diagnostics.
//! UI: PHYSICALLY CIRCULAR 360x360 DISPLAY, NOT SQUARE.
use super::{
    CatalogRow, MAX_BODY, ROWS, RequestMedia, Stats, base, hydrate, metadata_body, request_media,
    text,
};
use crate::{Cancellation, Failure, Result, account};
use bytes::Bytes;
use librespot_core::{session::Session, spotify_id::SpotifyId};
use librespot_protocol::{
    collection2v2::{PageRequest, PageResponse},
    extended_metadata::{
        BatchedEntityRequest, BatchedExtensionResponse, EntityRequest, ExtensionQuery,
    },
    extension_kind::ExtensionKind,
    metadata::{Album, Artist},
    playlist4_external::SelectedListContent,
};
use protobuf::{EnumOrUnknown, Message, MessageFull};
use rand::RngCore;
use serde::Serialize;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    time::Duration,
    sync::Arc,
};
use url::Url;
use zeroize::Zeroizing;

const HISTORY: usize = 64;
const CURSOR_LIMIT: usize = 2048;
const REQUESTS: u8 = 3;
const SCANS: usize = 2;
const ALBUM_TRACKS: usize = 256;
fn fail(kind: i32) -> Failure {
    Failure::new("library_browser", kind)
}
fn changed() -> Failure {
    Failure::new("library_changed", 9)
}
fn limit() -> Failure {
    Failure::new("library_limit", 8)
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Action {
    Playlists,
    Albums,
    Search(String),
    Filter(FilterRoot, String),
    Recent,
    Open(u8),
    Next,
    Previous,
    Back,
    Restart,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Playlists,
    Albums,
    Playlist,
    Album,
    Search,
    Tracks,
    Artists,
    Artist,
    Recent,
    Track,
    Filter,
    Liked,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Playlists => "playlists",
            Self::Albums => "albums",
            Self::Playlist => "playlist",
            Self::Album => "album",
            Self::Search => "search",
            Self::Tracks => "tracks",
            Self::Artists => "artists",
            Self::Artist => "artist",
            Self::Recent => "recent",
            Self::Track => "track",
            Self::Filter => "filter",
            Self::Liked => "tracks",
        }
    }
    fn containers(self) -> bool {
        matches!(self, Self::Playlists | Self::Albums | Self::Search | Self::Artists | Self::Artist | Self::Recent)
    }
}

#[derive(Clone, Serialize)]
pub struct EntryView {
    pub title: String,
    pub artist: String,
    pub kind: &'static str,
}
#[derive(Clone, Serialize)]
pub struct View {
    pub view: &'static str,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter_root: Option<FilterRoot>,
    pub entries: Vec<EntryView>,
    pub can_previous: bool,
    pub can_back: bool,
    pub scanning: bool,
}
impl View {
    pub fn is_container(&self) -> bool {
        (self.view == "filter" && self.filter_root != Some(FilterRoot::Liked)) || matches!(self.view, "playlists" | "albums" | "search" | "artists" | "artist" | "recent")
    }
}
#[derive(Clone)]
struct Entry {
    art: super::artwork::ImagePair,
    uri: String,
    title: String,
    artist: String,
    duration_ms: Option<u32>,
    owner: String, // Private rootlist identity; never exposed as artist.
}
impl Entry {
    fn bare(uri: String) -> Self {
        Self {
            uri,
            art: Default::default(),
            title: String::new(),
            artist: String::new(),
            duration_ms: None,
            owner: String::new(),
        }
    }
    fn track(&self) -> CatalogRow {
        CatalogRow {
            art: self.art,
            uri: self.uri.clone(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            duration_ms: self.duration_ms,
        }
    }
}
#[derive(Clone, Default)]
struct Cursor {
    offset: u32,
    token: String,
    pending: Vec<Entry>,
    terminal: bool,
    revision: Option<Vec<u8>>,
    sync: String,
}

// A category and its Back entry refer to the same bounded snapshot.
// Only the visible rows are copied for hydration.
type Section = (Kind, Arc<Vec<Entry>>);

#[derive(Clone)]
struct Frame {
    art: super::artwork::ImagePair,
    kind: Kind,
    uri: String,
    title: String,
    // A staged request can truncate its own history without copying pending
    // rows in up to 64 earlier checkpoints or modifying the published page.
    history: Vec<Arc<Cursor>>,
    page: usize,
    next: Cursor,
    rows: Vec<Entry>,
    inline: Option<Arc<Vec<Entry>>>,
    filter: Option<Filter>,
    liked_root: Option<super::paging::Pager>,
    sections: Vec<Section>,
}
impl Frame {
    fn new(kind: Kind, uri: String, title: String) -> Self {
        Self {
            kind,
            art: Default::default(),
            uri,
            title,
            history: vec![Arc::default()],
            page: 0,
            next: Cursor::default(),
            rows: Vec::new(),
            inline: None,
            filter: None,
            liked_root: None,
            sections: Vec::new(),
        }
    }
    fn containers(&self) -> bool {
        self.kind.containers() || self.filter.as_ref().is_some_and(|f| f.root != FilterRoot::Liked)
    }
    fn more(&self) -> bool {
        !self.next.pending.is_empty() || !self.next.terminal
    }
}
#[derive(Clone)]
pub struct Browser {
    username: Zeroizing<String>,
    parents: Vec<Frame>,
    current: Frame,
}
impl Browser {
    // Queue navigation only advances or restarts. Track metadata already
    // lives in QueueContext, so retain just the identity and forward cursor.
    pub fn queue_snapshot(&self) -> Result<(Self, String)> {
        let frame = &self.current;
        if !matches!(frame.kind, Kind::Playlist | Kind::Album)
            || frame.page >= frame.history.len() || frame.inline.is_some()
        {
            return Err(fail(9));
        }
        let mut current = Frame::new(frame.kind, frame.uri.clone(), frame.title.clone());
        current.next = frame.next.clone();
        let snapshot = Self { username: self.username.clone(), parents: Vec::new(), current };
        Ok((snapshot, frame.uri.clone()))
    }

    pub fn view(&self) -> View {
        let frame = &self.current;
        View {
            view: frame.kind.name(),
            title: frame.title.clone(),
            filter_root: frame.filter.as_ref().map(|f| f.root),
            entries: if frame.containers() {
                frame
                    .rows
                    .iter()
                    .enumerate().map(|(index, row)| EntryView {
                        title: row.title.clone(),
                        artist: row.artist.clone(),
                        kind: if !frame.sections.is_empty() {
                            frame.sections[index].0.name()
                        } else if frame.kind == Kind::Recent { "track" }
                        else if frame.kind == Kind::Artists { "artist" }
                        else if frame.kind == Kind::Albums || frame.filter.as_ref().is_some_and(|f| f.root == FilterRoot::Albums) { "album" }
                        else { "playlist" },
                    })
                    .collect()
            } else {
                Vec::new()
            },
            can_previous: frame.page > 0,
            can_back: !self.parents.is_empty(),
            scanning: frame.rows.is_empty() && frame.more(),
        }
    }
    pub fn artwork(&self) -> (Vec<super::artwork::ImagePair>, super::artwork::ImagePair) {
        (self.current.rows.iter().map(|row|row.art).collect(),self.current.art)
    }
    pub fn tracks(&self) -> Vec<CatalogRow> {
        if self.current.containers() {
            Vec::new()
        } else {
            self.current.rows.iter().map(Entry::track).collect()
        }
    }
    pub fn offset(&self) -> u32 {
        (self.current.page * ROWS) as u32
    }
    pub fn has_more(&self) -> bool {
        self.current.more()
    }
}

fn decode<M: Message>(body: &[u8]) -> Result<M> {
    decode_bounded(body,MAX_BODY)
}
fn decode_bounded<M:Message>(body:&[u8],maximum:usize)->Result<M> {
    if body.len()>maximum {return Err(limit());}
    M::parse_from_bytes(body).map_err(|_| fail(3))
}
fn typed_id(uri: &str, kind: &str) -> Result<SpotifyId> {
    let prefix = format!("spotify:{kind}:");
    let raw = uri.strip_prefix(&prefix).ok_or_else(|| fail(9))?;
    if raw.len() != 22 || !raw.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(fail(9));
    }
    let id = SpotifyId::from_base62(raw).map_err(|_| fail(9))?;
    if id.id == 0 || id.to_base62().map_err(|_| fail(9))? != raw {
        return Err(fail(9));
    }
    Ok(id)
}
fn playlist_uri(raw: &str) -> Result<Option<String>> {
    if raw.len() > 256 || !raw.starts_with("spotify:") || raw.chars().any(char::is_control) {
        return Err(fail(3));
    }
    let uri = if raw.starts_with("spotify:playlist:") {
        raw.to_owned()
    } else if let Some((user, id)) = raw
        .strip_prefix("spotify:user:")
        .and_then(|s| s.split_once(":playlist:"))
    {
        if user.is_empty() || user.contains(':') {
            return Err(fail(9));
        }
        format!("spotify:playlist:{id}")
    } else {
        return Ok(None);
    };
    typed_id(&uri, "playlist")?;
    Ok(Some(uri))
}
fn title(raw: &str, fallback: &str) -> String {
    let value = text(raw, 128);
    if value.trim().is_empty() {
        fallback.to_owned()
    } else {
        value
    }
}
fn advance_revision(cursor: &mut Cursor, value: Option<&Vec<u8>>) -> Result<()> {
    if value.is_some_and(|v| v.len() > 128) {
        return Err(limit());
    }
    if let (Some(old), Some(new)) = (&cursor.revision, value.filter(|v| !v.is_empty())) {
        if old != new {
            return Err(changed());
        }
    }
    if cursor.revision.is_none() {
        cursor.revision = value.filter(|v| !v.is_empty()).cloned();
    }
    Ok(())
}
fn list_page(body: &[u8], cursor: &mut Cursor, root: bool) -> Result<Vec<Entry>> {
    let value: SelectedListContent = decode(body)?;
    let contents = value.contents.as_ref().ok_or_else(|| fail(3))?;
    let position = i32::try_from(cursor.offset).map_err(|_| limit())?;
    let count = u32::try_from(contents.items.len()).map_err(|_| limit())?;
    let end = cursor.offset.checked_add(count).ok_or_else(limit)?;
    if contents.pos != Some(position)
        || contents.truncated.is_none()
        || contents.items.len() > ROWS
        || (contents.truncated() && contents.items.is_empty())
        || value
            .length
            .is_some_and(|n| n < 0 || end > n as u32 || (!contents.truncated() && end != n as u32))
        || contents
            .continuation_token
            .as_ref()
            .is_some_and(|s| s.len() > CURSOR_LIMIT)
        || value.multiple_heads == Some(true)
        || value.changes_require_resync == Some(true)
    {
        return Err(fail(3));
    }
    advance_revision(cursor, value.revision.as_ref())?;
    let aligned = contents.items.len() == contents.meta_items.len();
    let mut rows = Vec::new();
    for (index, item) in contents.items.iter().enumerate() {
        let raw = item.uri();
        if raw.len() > 256 || !raw.starts_with("spotify:") || raw.chars().any(char::is_control) {
            return Err(fail(3));
        }
        if root {
            let Some(uri) = playlist_uri(raw)? else {
                continue;
            }; // Folder markers consume raw positions.
            let meta = if aligned {
                contents.meta_items.get(index)
            } else {
                None
            };
            if meta.and_then(|m| m.status_code).is_some_and(|s| s != 200) {
                continue;
            }
            let name = meta
                .and_then(|m| m.attributes.as_ref())
                .and_then(|a| a.name.as_deref())
                .unwrap_or_default();
            let owner = meta.and_then(|m| m.owner_username.as_deref()).unwrap_or_default();
            let owner = if owner.len() <= 256 && !owner.chars().any(char::is_control) {
                owner.to_owned()
            } else { String::new() };
            rows.push(Entry {
                art: Default::default(),
                uri,
                title: title(name, "Playlist"),
                artist: String::new(),
                owner,
                duration_ms: None,
            });
        } else if raw.starts_with("spotify:track:") {
            typed_id(raw, "track")?;
            rows.push(Entry::bare(raw.to_owned()));
        }
    }
    cursor.offset = end;
    cursor.terminal = !contents.truncated();
    Ok(rows)
}
fn collection_page(body: &[u8], cursor: &mut Cursor, seen: &HashSet<Cow<'_, str>>) -> Result<Vec<Entry>> {
    let value: PageResponse = decode(body)?;
    if value.items.len() > 50
        || value.next_page_token.len() > CURSOR_LIMIT
        || value.sync_token.len() > CURSOR_LIMIT
        || value.next_page_token.chars().any(char::is_control)
        || value.sync_token.chars().any(char::is_control)
        || (!value.next_page_token.is_empty()
            && (value.next_page_token == cursor.token || seen.contains(value.next_page_token.as_str())))
    {
        return Err(fail(3));
    }
    if !cursor.sync.is_empty() && !value.sync_token.is_empty() && cursor.sync != value.sync_token {
        return Err(changed());
    }
    if cursor.sync.is_empty() {
        cursor.sync = value.sync_token;
    }
    let mut rows = Vec::new();
    for item in value.items {
        if item.uri.len() > 256 || item.uri.chars().any(char::is_control) {
            return Err(fail(3));
        }
        if !item.is_removed && item.uri.starts_with("spotify:album:") {
            typed_id(&item.uri, "album")?;
            rows.push(Entry::bare(item.uri));
        }
    }
    cursor.terminal = value.next_page_token.is_empty();
    cursor.token = value.next_page_token;
    Ok(rows)
}
fn album_request(uris: &[String]) -> Result<Vec<u8>> {
    if uris.is_empty() || uris.len() > 50 {
        return Err(limit());
    }
    let mut seen = HashSet::new();
    let mut requests = Vec::new();
    for uri in uris {
        typed_id(uri, "album")?;
        if !seen.insert(uri) {
            return Err(fail(9));
        }
        requests.push(EntityRequest {
            entity_uri: uri.clone(),
            query: vec![ExtensionQuery {
                extension_kind: EnumOrUnknown::new(ExtensionKind::ALBUM_V4),
                ..Default::default()
            }],
            ..Default::default()
        });
    }
    BatchedEntityRequest {
        entity_request: requests,
        ..Default::default()
    }
    .write_to_bytes()
    .map_err(|_| fail(3))
}
fn albums_from_metadata(body: &[u8], uris: &[String]) -> Result<HashMap<String, Album>> {
    if uris.is_empty() || uris.len() > 50 {
        return Err(limit());
    }
    if body.len()>super::metadata_limit(uris.len()) {return Err(limit());}
    let value = BatchedExtensionResponse::parse_from_bytes(body).map_err(|_|fail(3))?;
    if value.extended_metadata.len() != 1 {
        return Err(fail(3));
    }
    let array = &value.extended_metadata[0];
    if array.extension_kind.enum_value() != Ok(ExtensionKind::ALBUM_V4)
        || array.header.as_ref().map(|h| h.provider_error_status) != Some(200)
        || array.extension_data.len() != uris.len()
    {
        return Err(fail(7));
    }
    let wanted = uris.iter().collect::<HashSet<_>>();
    if wanted.len() != uris.len() {
        return Err(fail(9));
    }
    let mut result = HashMap::new();
    for entity in &array.extension_data {
        if !wanted.contains(&entity.entity_uri)
            || entity.header.as_ref().map(|h| h.status_code) != Some(200)
        {
            return Err(fail(9));
        }
        let any = entity.extension_data.as_ref().ok_or_else(|| fail(3))?;
        if any.type_url != format!("type.googleapis.com/{}", Album::descriptor().full_name()) {
            return Err(fail(9));
        }
        let album: Album = decode(&any.value)?;
        if album.gid.as_deref() != Some(typed_id(&entity.entity_uri, "album")?.to_raw().as_slice())
        {
            return Err(fail(9));
        }
        if result.insert(entity.entity_uri.clone(), album).is_some() {
            return Err(fail(9));
        }
    }
    Ok(result)
}
fn album_track_uris(album: &Album) -> Result<Vec<String>> {
    if album.disc.len() > ALBUM_TRACKS {
        return Err(limit());
    }
    let mut rows = Vec::new();
    for disc in &album.disc {
        for track in &disc.track {
            if rows.len() == ALBUM_TRACKS {
                return Err(limit());
            }
            let id = SpotifyId::from_raw(track.gid.as_deref().ok_or_else(|| fail(3))?)
                .map_err(|_| fail(9))?;
            if id.id == 0 {
                return Err(fail(9));
            }
            rows.push(format!(
                "spotify:track:{}",
                id.to_base62().map_err(|_| fail(9))?
            ));
        }
    }
    Ok(rows)
}
fn unique(rows: &[Entry]) -> Vec<String> {
    let mut seen = HashSet::new();
    rows.iter()
        .filter(|row| seen.insert(row.uri.clone()))
        .map(|row| row.uri.clone())
        .collect()
}
fn hydrate_occurrences(rows: &mut [Entry], hydrated: Vec<CatalogRow>) -> Result<()> {
    let by_id = hydrated
        .into_iter()
        .map(|row| (row.uri.clone(), row))
        .collect::<HashMap<_, _>>();
    for row in rows {
        let metadata = by_id.get(&row.uri).ok_or_else(|| fail(9))?;
        row.title = metadata.title.clone();
        row.artist = metadata.artist.clone();
        row.duration_ms = metadata.duration_ms;
        row.art = metadata.art;
    }
    Ok(())
}

enum Target<'a> {
    Rootlist(u32, usize),
    Playlist(&'a str, u32),
    Collection,
    Metadata,
}
fn target_url(raw: &str, username: &str, country: &str, target: &Target<'_>) -> Result<Url> {
    let mut url = base(raw, "library_browser")?;
    match target {
        Target::Rootlist(offset, length) => {
            url.path_segments_mut()
                .map_err(|_| fail(3))?
                .clear()
                .extend(["playlist", "v2", "user", username, "rootlist"]);
            url.query_pairs_mut()
                .append_pair(
                    "decorate",
                    "revision,attributes,length,owner,capabilities,status_code",
                )
                .append_pair("from", &offset.to_string())
                .append_pair("length", &length.to_string());
        }
        Target::Playlist(uri, offset) => {
            let id = typed_id(uri, "playlist")?
                .to_base62()
                .map_err(|_| fail(9))?;
            url.set_path(&format!("/playlist/v2/playlist/{id}"));
            url.query_pairs_mut()
                .append_pair("decorate", "revision,length,attributes,owner")
                .append_pair("from", &offset.to_string())
                .append_pair("length", &ROWS.to_string());
        }
        Target::Collection => url.set_path("/collection/v2/paging"),
        Target::Metadata => {
            if country.len() > 2 || !country.bytes().all(|b| b.is_ascii_uppercase()) {
                return Err(fail(9));
            }
            url.set_path("/extended-metadata/v0/extended-metadata");
            url.query_pairs_mut()
                .append_pair("product", "0")
                .append_pair("country", country)
                .append_pair("salt", &rand::rng().next_u32().to_string());
        }
    }
    Ok(url)
}
fn session_matches(session: &Session, username: &str) -> Result<()> {
    if session.is_invalid() || session.username() != username {
        Err(fail(9))
    } else {
        Ok(())
    }
}
struct Budget {
    remaining: u8,
}
impl Budget {
    fn charge(&mut self) -> Result<()> {
        self.remaining = self.remaining.checked_sub(1).ok_or_else(limit)?;
        Ok(())
    }
}
async fn fetch(
    session: &Session,
    username: &str,
    target: Target<'_>,
    body: Option<Vec<u8>>,
    budget: &mut Budget,
) -> Result<Bytes> {
    session_matches(session, username)?;
    if body.as_ref().is_some_and(|b| b.len() > MAX_BODY) {
        return Err(limit());
    }
    budget.charge()?;
    let media = if matches!(target, Target::Collection) {
        RequestMedia::Collection
    } else {
        RequestMedia::Protobuf
    };
    let response_limit=if matches!(target,Target::Metadata) {
        let count=body.as_ref().and_then(|b|BatchedEntityRequest::parse_from_bytes(b).ok()).map_or(1,|v|v.entity_request.len());
        if body.as_ref().and_then(|b|BatchedEntityRequest::parse_from_bytes(b).ok()).is_some_and(|v|
            v.entity_request.len()==1 && v.entity_request[0].query.iter().any(|q|q.extension_kind.enum_value()==Ok(ExtensionKind::ARTIST_V4))) {ARTIST_BODY}
        else {super::metadata_limit(count)}
    }else{MAX_BODY};
    let operation = async {
        let raw = session
            .spclient()
            .base_url()
            .await
            .map_err(|e| Failure::core("library_browser", e))?;
        let url = target_url(&raw, username, &session.country(), &target)?;
        let mut attempted = false;
        let mut status = 0;
        super::request_media_bounded(
            session,
            url,
            body,
            media,
            "library_browser",
            &mut attempted,
            &mut status,
            response_limit,
        )
        .await
    };
    let body = tokio::time::timeout(Duration::from_secs(10), operation)
        .await
        .map_err(|_| fail(4))??;
    session_matches(session, username)?;
    Ok(body)
}
async fn load_frame(
    session: &Session,
    username: &str,
    frame: &mut Frame,
    budget: &mut Budget,
    search_slot: &mut usize,
) -> Result<()> {
    let mut cursor = frame
        .history
        .get(frame.page)
        .map(|checkpoint| Cursor::clone(checkpoint))
        .ok_or_else(|| fail(9))?;
    // Carry the newest observed revision/sync into a backwards refetch too.
    if cursor.revision.is_none() {
        cursor.revision = frame.next.revision.clone();
    }
    if cursor.sync.is_empty() {
        cursor.sync = frame.next.sync.clone();
    }
    let mut rows = Vec::new();
    if frame.kind == Kind::Filter {
        filter_page(frame)?;
        return Ok(());
    } else if frame.kind == Kind::Search {
        frame.sections = pathfinder_search(session, username, &frame.uri, budget, search_slot).await?;
        frame.rows = section_rows(&frame.sections);
        frame.next.terminal = true;
        return Ok(());
    } else if frame.kind == Kind::Artist {
        let body = fetch(session, username, Target::Metadata, Some(artist_request(&frame.uri)?), budget).await?;
        let artist = artist_metadata(&body, &frame.uri)?;
        frame.title = title(artist.name.as_deref().unwrap_or_default(), "Artist");
        frame.art = super::artwork::ImagePair::from_group(artist.portrait_group.as_ref());
        frame.sections = artist_sections(&artist, &session.country())?;
        frame.rows = section_rows(&frame.sections);
        frame.next.terminal = true;
        return Ok(());
    } else if let Some(inline) = &frame.inline {
        let start = cursor.offset as usize;
        if start > inline.len() { return Err(changed()); }
        rows = inline.iter().skip(start).take(ROWS).cloned().collect();
        cursor.offset += rows.len() as u32;
        cursor.terminal = cursor.offset as usize == inline.len();
    } else if frame.kind == Kind::Album {
        let uris = vec![frame.uri.clone()];
        let body = fetch(
            session,
            username,
            Target::Metadata,
            Some(album_request(&uris)?),
            budget,
        )
        .await?;
        let album = albums_from_metadata(&body, &uris)?
            .remove(&frame.uri)
            .ok_or_else(|| fail(9))?;
        let tracks = album_track_uris(&album)?;
        let ordered = openssl::sha::sha256(tracks.join("\n").as_bytes()).to_vec();
        advance_revision(&mut cursor, Some(&ordered))?;
        let start = cursor.offset as usize;
        if start > tracks.len() {
            return Err(changed());
        }
        rows = tracks
            .iter()
            .skip(start)
            .take(ROWS)
            .cloned()
            .map(Entry::bare)
            .collect();
        cursor.offset = cursor
            .offset
            .checked_add(rows.len() as u32)
            .ok_or_else(limit)?;
        cursor.terminal = cursor.offset as usize == tracks.len();
        frame.title = title(album.name.as_deref().unwrap_or_default(), "Album");
        frame.art = super::artwork::ImagePair::from_group(album.cover_group.as_ref());
    } else {
        let mut seen = frame
            .history
            .iter()
            .take(frame.page + 1)
            .map(|c| Cow::Borrowed(c.token.as_str()))
            .filter(|t| !t.is_empty())
            .collect::<HashSet<_>>();
        let mut scans = 0;
        loop {
            let take = (ROWS - rows.len()).min(cursor.pending.len());
            rows.extend(cursor.pending.drain(..take));
            if rows.len() == ROWS || cursor.terminal || scans == SCANS {
                break;
            }
            scans += 1;
            cursor.pending = if frame.kind == Kind::Albums {
                let request = PageRequest {
                    username: username.to_owned(),
                    set: "collection".to_owned(),
                    pagination_token: cursor.token.clone(),
                    limit: 50,
                    ..Default::default()
                }
                .write_to_bytes()
                .map_err(|_| fail(3))?;
                let body =
                    fetch(session, username, Target::Collection, Some(request), budget).await?;
                let pending = collection_page(&body, &mut cursor, &seen)?;
                if !cursor.token.is_empty() {
                    seen.insert(Cow::Owned(cursor.token.clone()));
                }
                pending
            } else {
                let target = if frame.kind == Kind::Playlists {
                    Target::Rootlist(cursor.offset, ROWS)
                } else {
                    Target::Playlist(&frame.uri, cursor.offset)
                };
                let body = fetch(session, username, target, None, budget).await?;
                list_page(&body, &mut cursor, frame.kind == Kind::Playlists)?
            };
        }
    }
    if rows.len() > ROWS || cursor.pending.len() > 50 {
        return Err(limit());
    }
    if frame.kind == Kind::Albums && !rows.is_empty() {
        let uris = unique(&rows);
        let body = fetch(
            session,
            username,
            Target::Metadata,
            Some(album_request(&uris)?),
            budget,
        )
        .await?;
        let metadata = albums_from_metadata(&body, &uris)?;
        for row in &mut rows {
            let album = metadata.get(&row.uri).ok_or_else(|| fail(9))?;
            row.title = title(album.name.as_deref().unwrap_or_default(), "Album");
            row.art = super::artwork::ImagePair::from_group(album.cover_group.as_ref());
            row.artist = text(
                album
                    .artist
                    .first()
                    .and_then(|a| a.name.as_deref())
                    .unwrap_or_default(),
                96,
            );
        }
    } else if !frame.containers() && !rows.is_empty() {
        let uris = unique(&rows);
        let body = fetch(
            session,
            username,
            Target::Metadata,
            Some(metadata_body(&uris)?),
            budget,
        )
        .await?;
        hydrate_occurrences(&mut rows, hydrate(&body, &uris, &mut Stats::default())?)?;
    }
    frame.rows = rows;
    frame.next = cursor;
    Ok(())
}

fn prepare(username: &str, action: Action, prior: Option<&Browser>) -> Result<(Browser, bool)> {
    if let Action::Search(query) = &action {
        if query.trim().is_empty() || query.len() > 96 || query.chars().any(char::is_control) { return Err(fail(3)); }
        return Ok((Browser { username: Zeroizing::new(username.to_owned()), parents: Vec::new(),
            current: Frame::new(Kind::Search, query.clone(), title(query, "Search")) }, true));
    }
    if matches!(action, Action::Playlists | Action::Albums) {
        let (kind, title) = if action == Action::Playlists {
            (Kind::Playlists, "Playlists")
        } else {
            (Kind::Albums, "Albums")
        };
        return Ok((
            Browser {
                username: Zeroizing::new(username.to_owned()),
                parents: Vec::new(),
                current: Frame::new(kind, String::new(), title.to_owned()),
            },
            true,
        ));
    }
    let mut browser = prior
        .filter(|p| p.username.as_str() == username)
        .cloned()
        .ok_or_else(|| fail(9))?;
    match action {
        Action::Open(index) => {
            if !browser.current.containers() { return Err(fail(9)); }
            if browser.parents.len() >= 5 { return Err(limit()); }
            let row = browser.current.rows.get(index as usize).ok_or_else(|| fail(9))?;
            let child = if let Some((kind, rows)) = browser.current.sections.get(index as usize) {
                let mut child = Frame::new(*kind, String::new(), row.title.clone());
                child.inline = Some(rows.clone());
                child
            } else {
                let kind = if row.uri.starts_with("spotify:album:") { Kind::Album }
                    else if row.uri.starts_with("spotify:artist:") { Kind::Artist }
                    else if row.uri.starts_with("spotify:track:") { Kind::Track }
                    else { Kind::Playlist };
                let mut child = Frame::new(kind, row.uri.clone(), row.title.clone());
                if kind == Kind::Track { child.inline = Some(Arc::new(vec![row.clone()])); }
                child
            };
            browser.parents.push(std::mem::replace(&mut browser.current, child));
        }
        Action::Restart => {
            if browser.current.containers() {return Err(fail(9));}
            browser.current=Frame::new(browser.current.kind,browser.current.uri.clone(),browser.current.title.clone());
        }
        Action::Next => {
            if !browser.current.more() {
                return Err(fail(9));
            }
            if browser.current.page + 1 >= HISTORY {
                return Err(limit());
            }
            let frame = &mut browser.current;
            frame.history.truncate(frame.page + 1);
            // load_frame reads this checkpoint and supplies the new forward cursor.
            frame.history.push(Arc::new(std::mem::take(&mut frame.next)));
            frame.page += 1;
        }
        Action::Previous => {
            browser.current.page = browser.current.page.checked_sub(1).ok_or_else(|| fail(9))?;
        }
        Action::Back => {
            browser.current = browser.parents.pop().ok_or_else(|| fail(9))?;
            return Ok((browser, false));
        }
        _ => return Err(fail(9)),
    }
    Ok((browser, true))
}
/// Caller serializes jobs, binds instance+catalog generation and discards stale results.
pub async fn native(
    session: &Session,
    action: Action,
    prior: Option<&Browser>,
    cancel: &mut Cancellation,
) -> Result<Browser> {
    native_cached(session, action, prior, cancel, &mut BrowserCache::default()).await
}
pub async fn native_cached(
    session: &Session,
    action: Action,
    prior: Option<&Browser>,
    cancel: &mut Cancellation,
    cache: &mut BrowserCache,
) -> Result<Browser> {
    let username = Zeroizing::new(session.username());
    if !account::valid_native_username(&username) {
        return Err(fail(9));
    }
    cache.bind(session);
    session_matches(session, &username)?;
    if let Action::Filter(root, query) = action {
        return native_filter(session, &username, root, query, prior, cancel, cache).await;
    }
    let (mut browser, load) = prepare(&username, action, prior)?;
    let operation = async {
        if load {
            load_frame(
                session,
                &username,
                &mut browser.current,
                &mut Budget { remaining: REQUESTS },
                &mut cache.search_slot,
            )
            .await?;
        }
        session_matches(session, &username)?;
        Ok(browser)
    };
    tokio::select! { biased;
        _=cancel.as_mut()=>Err(fail(1)),
        result=tokio::time::timeout(Duration::from_secs(30),operation)=>result.map_err(|_|fail(4))?,
    }
}

include!("discovery.rs");
include!("library_filter.rs");

#[cfg(test)]
#[path = "library_browser_tests.rs"]
mod tests;
