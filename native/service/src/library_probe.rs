//! Explicit read-only probe, installed as catalog::library_probe. Never starts itself.
//! PHYSICALLY CIRCULAR 360x360: later UI consumers retain five rows, not a full library.
use super::{MAX_BODY, ROWS, RequestMedia, Stats, base, hydrate, metadata_body, request_media};
use crate::{Cancellation, Failure, account};
use bytes::Bytes;
use librespot_core::{session::Session, spotify_id::SpotifyId};
use librespot_protocol::{
    collection2v2::{PageRequest, PageResponse},
    extended_metadata::{
        BatchedEntityRequest, BatchedExtensionResponse, EntityRequest, ExtensionQuery,
    },
    extension_kind::ExtensionKind,
    metadata::Album,
    playlist4_external::SelectedListContent,
};
use protobuf::{EnumOrUnknown, Message, MessageFull};
use rand::RngCore;
use serde::Serialize;
use std::{collections::HashSet, time::Duration};
use tokio::time::Instant;
use url::Url;
use zeroize::Zeroizing;

const PHASE: &str = "library_probe";
const REQUESTS: usize = 7;
const CURSOR_LIMIT: usize = 2048;
// Codes: 0 none, 1 canceled, 2 deadline, 3 request, 4 schema, 5 identity, 6 bound.
#[derive(Clone, Copy, Debug)]
struct Refusal {
    code: u8,
    kind: i32,
}
type ProbeResult<T> = std::result::Result<T, Refusal>;
fn reject(code: u8) -> Refusal {
    Refusal { code, kind: 0 }
}
fn source_failure(f: Failure) -> Refusal {
    Refusal {
        code: if f.kind == 8 { 6 } else { 3 },
        kind: f.kind,
    }
}

#[derive(Default, Serialize)]
pub struct RequestReport {
    // 1 rootlist, 2 playlist range, 3 playlist tracks, 4 collection,
    // 5 album metadata, 6 album tracks. Unused slots remain zero.
    phase: u8,
    attempted: bool,
    http_status: u16,
    body_bytes: usize,
}
#[derive(Default, Serialize)]
struct ListGeometry {
    total: i32,
    length_present: bool,
    position: i32,
    items: usize,
    meta_items: usize,
    truncated: bool,
    revision_bytes: usize,
    revision_present: bool,
    decorations_aligned: bool,
}
#[derive(Default, Serialize)]
pub struct BranchReport {
    // 0 not completed, 1 qualified sampled path, 2 inconclusive, 3 refused.
    outcome: u8,
    failure_code: u8,
    failure_kind: i32,
    root_items: usize,
    matching_items: usize,
    decorated_names: usize,
    folder_markers: usize,
    skipped_items: usize,
    continuation_present: bool,
    root_schema_valid: bool,
    context_schema_valid: bool,
    identity_matched: bool,
    disc_count: usize,
    track_occurrences: usize,
    unique_tracks_hydrated: usize,
    duplicate_occurrences: usize,
    root_geometry: ListGeometry,
    context_geometry: ListGeometry,
}
#[derive(Default, Serialize)]
pub struct ProbeReport {
    schema_version: u8,
    completed: bool,
    failure_code: u8,
    library_request_count: usize,
    elapsed_ms: u64,
    audio_requested: bool,
    requests: [RequestReport; REQUESTS],
    playlists: BranchReport,
    albums: BranchReport,
}

fn decode<M: Message>(body: &[u8]) -> ProbeResult<M> {
    if body.len() > MAX_BODY {
        return Err(reject(6));
    }
    M::parse_from_bytes(body).map_err(|_| reject(4))
}
fn typed_id(uri: &str, kind: &str) -> ProbeResult<SpotifyId> {
    let prefix = format!("spotify:{kind}:");
    let raw = uri.strip_prefix(&prefix).ok_or_else(|| reject(5))?;
    if raw.len() != 22 || !raw.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(reject(5));
    }
    let id = SpotifyId::from_base62(raw).map_err(|_| reject(5))?;
    if id.id == 0 || id.to_base62().map_err(|_| reject(5))? != raw {
        return Err(reject(5));
    }
    Ok(id)
}
fn playlist_uri(raw: &str) -> ProbeResult<Option<String>> {
    if raw.len() > 256 || raw.chars().any(char::is_control) {
        return Err(reject(6));
    }
    let uri = if raw.starts_with("spotify:playlist:") {
        raw.to_owned()
    } else if let Some((user, id)) = raw
        .strip_prefix("spotify:user:")
        .and_then(|s| s.split_once(":playlist:"))
    {
        if user.is_empty() || user.contains(':') {
            return Err(reject(5));
        }
        format!("spotify:playlist:{id}")
    } else {
        return Ok(None);
    };
    typed_id(&uri, "playlist")?;
    Ok(Some(uri))
}

fn list(
    body: &[u8],
    limit: usize,
    _root: bool,
    geometry: &mut ListGeometry,
) -> ProbeResult<SelectedListContent> {
    let value: SelectedListContent = decode(body)?;
    let contents = value.contents.as_ref().ok_or_else(|| reject(4))?;
    *geometry = ListGeometry {
        total: value.length.unwrap_or(-1),
        length_present: value.length.is_some(),
        position: contents.pos.unwrap_or(-1),
        items: contents.items.len(),
        meta_items: contents.meta_items.len(),
        truncated: contents.truncated(),
        revision_bytes: value.revision.as_ref().map_or(0, Vec::len),
        revision_present: value.revision.is_some(),
        decorations_aligned: contents.meta_items.len() == contents.items.len(),
    };
    if contents.pos != Some(0)
        || contents.truncated.is_none()
        || contents.items.len() > limit
        || (contents.truncated() && contents.items.is_empty())
        || value.length.is_some_and(|length| {
            length < 0
                || contents.items.len() > length as usize
                || (!contents.truncated() && contents.items.len() != length as usize)
        })
        || contents
            .continuation_token
            .as_ref()
            .is_some_and(|s| s.len() > CURSOR_LIMIT)
        || value.revision.as_ref().is_some_and(|v| v.len() > 128)
        || value.multiple_heads == Some(true)
        || value.changes_require_resync == Some(true)
    {
        return Err(reject(4));
    }
    Ok(value)
}
fn rootlist(body: &[u8], stats: &mut BranchReport) -> ProbeResult<Option<String>> {
    let value = list(body, 10, true, &mut stats.root_geometry)?;
    let contents = value.contents.as_ref().ok_or_else(|| reject(4))?;
    stats.root_schema_valid = true;
    stats.root_items = contents.items.len();
    stats.continuation_present = contents.truncated();
    let mut first = None;
    for (index, item) in contents.items.iter().enumerate() {
        // Decoration absence/misalignment is unknown presentation data, not an
        // invalid list. Never guess which metadata entry belongs to this item.
        let meta = if stats.root_geometry.decorations_aligned {
            contents.meta_items.get(index)
        } else {
            None
        };
        let uri = item.uri();
        if uri.starts_with("spotify:start-group:") || uri.starts_with("spotify:end-group:") {
            if uri.len() > 256 {
                return Err(reject(6));
            }
            stats.folder_markers += 1;
            continue;
        }
        let Some(uri) = playlist_uri(uri)? else {
            stats.skipped_items += 1;
            continue;
        };
        if meta
            .and_then(|m| m.status_code)
            .is_some_and(|status| status != 200)
        {
            stats.skipped_items += 1;
            continue;
        }
        stats.matching_items += 1;
        stats.decorated_names += usize::from(
            meta.and_then(|m| m.attributes.as_ref())
                .and_then(|a| a.name.as_ref())
                .is_some_and(|name| !name.is_empty()),
        );
        if first.is_none() {
            first = Some(uri);
        }
    }
    Ok(first)
}
fn playlist_sample_qualified(stats: &BranchReport) -> bool {
    stats.unique_tracks_hydrated > 0
        && stats.matching_items > 0
        && stats.decorated_names == stats.matching_items
        && stats.root_geometry.decorations_aligned
        && [&stats.root_geometry, &stats.context_geometry]
            .iter()
            .all(|g| g.length_present && g.revision_present && g.revision_bytes > 0)
}
fn playlist_tracks(body: &[u8], stats: &mut BranchReport) -> ProbeResult<Vec<String>> {
    let value = list(body, ROWS, false, &mut stats.context_geometry)?;
    stats.context_schema_valid = true;
    let mut tracks = Vec::new();
    for item in &value.contents.as_ref().ok_or_else(|| reject(4))?.items {
        let uri = item.uri();
        if uri.len() > 256 || !uri.starts_with("spotify:") || uri.chars().any(char::is_control) {
            return Err(reject(4));
        }
        if uri.starts_with("spotify:track:") {
            typed_id(uri, "track")?;
            tracks.push(uri.to_owned()); // Keep repeated occurrences in provider order.
        } else {
            stats.skipped_items += 1;
        }
    }
    Ok(tracks)
}
fn saved_albums(
    body: &[u8],
    previous: &str,
    stats: &mut BranchReport,
) -> ProbeResult<(Option<String>, String)> {
    let value: PageResponse = decode(body)?;
    if value.items.len() > 50
        || value.next_page_token.len() > CURSOR_LIMIT
        || value.sync_token.len() > CURSOR_LIMIT
        || (!value.next_page_token.is_empty() && value.next_page_token == previous)
    {
        return Err(reject(6));
    }
    stats.root_schema_valid = true;
    stats.root_items += value.items.len();
    stats.continuation_present = !value.next_page_token.is_empty();
    let mut first = None;
    for item in value.items {
        if item.uri.len() > 256 || item.uri.chars().any(char::is_control) {
            return Err(reject(6));
        }
        if !item.is_removed && item.uri.starts_with("spotify:album:") {
            typed_id(&item.uri, "album")?;
            stats.matching_items += 1;
            if first.is_none() {
                first = Some(item.uri);
            }
        } else {
            stats.skipped_items += 1;
        }
    }
    Ok((first, value.next_page_token))
}
fn album_request(uri: &str) -> ProbeResult<Vec<u8>> {
    typed_id(uri, "album")?;
    BatchedEntityRequest {
        entity_request: vec![EntityRequest {
            entity_uri: uri.to_owned(),
            query: vec![ExtensionQuery {
                extension_kind: EnumOrUnknown::new(ExtensionKind::ALBUM_V4),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    }
    .write_to_bytes()
    .map_err(|_| reject(4))
}
fn album_tracks(body: &[u8], uri: &str, stats: &mut BranchReport) -> ProbeResult<Vec<String>> {
    let id = typed_id(uri, "album")?;
    let value: BatchedExtensionResponse = decode(body)?;
    if value.extended_metadata.len() != 1 {
        return Err(reject(4));
    }
    let array = &value.extended_metadata[0];
    if array.extension_kind.enum_value() != Ok(ExtensionKind::ALBUM_V4)
        || array.header.as_ref().map(|h| h.provider_error_status) != Some(200)
        || array.extension_data.len() != 1
    {
        return Err(reject(4));
    }
    let entity = &array.extension_data[0];
    let any = entity.extension_data.as_ref().ok_or_else(|| reject(4))?;
    if entity.entity_uri != uri
        || entity.header.as_ref().map(|h| h.status_code) != Some(200)
        || any.type_url != format!("type.googleapis.com/{}", Album::descriptor().full_name())
    {
        return Err(reject(5));
    }
    let album: Album = decode(&any.value)?;
    if album.gid.as_deref() != Some(id.to_raw().as_slice()) {
        return Err(reject(5));
    }
    if album.disc.len() > 256 {
        return Err(reject(6));
    }
    let mut tracks = Vec::new();
    for disc in &album.disc {
        for track in &disc.track {
            if tracks.len() == 256 {
                return Err(reject(6));
            }
            let id = SpotifyId::from_raw(track.gid.as_deref().ok_or_else(|| reject(4))?)
                .map_err(|_| reject(5))?;
            if id.id == 0 {
                return Err(reject(5));
            }
            tracks.push(format!(
                "spotify:track:{}",
                id.to_base62().map_err(|_| reject(5))?
            ));
        }
    }
    stats.context_schema_valid = true;
    stats.identity_matched = true;
    stats.disc_count = album.disc.len();
    Ok(tracks)
}
fn unique_window(tracks: &[String], stats: &mut BranchReport) -> Vec<String> {
    stats.track_occurrences = tracks.len();
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for (index, uri) in tracks.iter().enumerate() {
        if !seen.insert(uri) {
            stats.duplicate_occurrences += 1;
        } else if index < ROWS {
            unique.push(uri.clone());
        }
    }
    unique
}

enum Target<'a> {
    Rootlist,
    Playlist(&'a str),
    Collection,
    Metadata,
}
fn target_url(raw: &str, username: &str, country: &str, target: &Target<'_>) -> ProbeResult<Url> {
    let mut url = base(raw, PHASE).map_err(source_failure)?;
    match target {
        Target::Rootlist => {
            url.path_segments_mut()
                .map_err(|_| reject(4))?
                .clear()
                .extend(["playlist", "v2", "user", username, "rootlist"]);
            url.query_pairs_mut()
                .append_pair(
                    "decorate",
                    "revision,attributes,length,owner,capabilities,status_code",
                )
                .append_pair("from", "0")
                .append_pair("length", "10");
        }
        Target::Playlist(uri) => {
            let id = typed_id(uri, "playlist")?
                .to_base62()
                .map_err(|_| reject(5))?;
            url.set_path(&format!("/playlist/v2/playlist/{id}"));
            url.query_pairs_mut()
                .append_pair("decorate", "revision,length,attributes,owner")
                .append_pair("from", "0")
                .append_pair("length", "5");
        }
        Target::Collection => url.set_path("/collection/v2/paging"),
        Target::Metadata => {
            if country.len() > 2 || !country.bytes().all(|b| b.is_ascii_uppercase()) {
                return Err(reject(5));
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
fn session_matches(session: &Session, username: &str) -> ProbeResult<()> {
    if session.is_invalid() || session.username() != username {
        Err(reject(5))
    } else {
        Ok(())
    }
}
async fn fetch(
    session: &Session,
    username: &str,
    target: Target<'_>,
    body: Option<Vec<u8>>,
    phase: u8,
    report: &mut ProbeReport,
) -> ProbeResult<Bytes> {
    session_matches(session, username)?;
    if report.library_request_count >= REQUESTS || body.as_ref().is_some_and(|b| b.len() > MAX_BODY)
    {
        return Err(reject(6));
    }
    let slot = report.library_request_count;
    report.library_request_count += 1;
    let row = &mut report.requests[slot];
    row.phase = phase;
    let media = if matches!(target, Target::Collection) {
        RequestMedia::Collection
    } else {
        RequestMedia::Protobuf
    };
    let operation = async {
        let raw = session
            .spclient()
            .base_url()
            .await
            .map_err(|e| source_failure(Failure::core(PHASE, e)))?;
        let url = target_url(&raw, username, &session.country(), &target)?;
        request_media(
            session,
            url,
            body,
            media,
            PHASE,
            &mut row.attempted,
            &mut row.http_status,
        )
        .await
        .map_err(source_failure)
    };
    let body = tokio::time::timeout(Duration::from_secs(10), operation)
        .await
        .map_err(|_| reject(2))??;
    row.body_bytes = body.len();
    session_matches(session, username)?;
    Ok(body)
}
async fn track_headers(
    session: &Session,
    username: &str,
    tracks: &[String],
    playlist: bool,
    report: &mut ProbeReport,
) -> ProbeResult<()> {
    let stats = if playlist {
        &mut report.playlists
    } else {
        &mut report.albums
    };
    let unique = unique_window(tracks, stats);
    if unique.is_empty() {
        return Ok(());
    }
    let request = metadata_body(&unique).map_err(source_failure)?;
    let body = fetch(
        session,
        username,
        Target::Metadata,
        Some(request),
        if playlist { 3 } else { 6 },
        report,
    )
    .await?;
    let rows = hydrate(&body, &unique, &mut Stats::default()).map_err(source_failure)?;
    let stats = if playlist {
        &mut report.playlists
    } else {
        &mut report.albums
    };
    stats.unique_tracks_hydrated = rows.len();
    stats.identity_matched = true;
    Ok(())
}
async fn playlists(
    session: &Session,
    username: &str,
    report: &mut ProbeReport,
) -> ProbeResult<bool> {
    let body = fetch(session, username, Target::Rootlist, None, 1, report).await?;
    let Some(uri) = rootlist(&body, &mut report.playlists)? else {
        return Ok(false);
    };
    let body = fetch(session, username, Target::Playlist(&uri), None, 2, report).await?;
    let tracks = playlist_tracks(&body, &mut report.playlists)?;
    track_headers(session, username, &tracks, true, report).await?;
    Ok(playlist_sample_qualified(&report.playlists))
}
async fn albums(session: &Session, username: &str, report: &mut ProbeReport) -> ProbeResult<bool> {
    let mut cursor = Zeroizing::new(String::new());
    for _ in 0..2 {
        let request = PageRequest {
            username: username.to_owned(),
            set: "collection".to_owned(),
            pagination_token: cursor.to_string(),
            limit: 50,
            ..Default::default()
        }
        .write_to_bytes()
        .map_err(|_| reject(4))?;
        let body = fetch(
            session,
            username,
            Target::Collection,
            Some(request),
            4,
            report,
        )
        .await?;
        let (album, next) = saved_albums(&body, &cursor, &mut report.albums)?;
        if let Some(uri) = album {
            let body = fetch(
                session,
                username,
                Target::Metadata,
                Some(album_request(&uri)?),
                5,
                report,
            )
            .await?;
            let tracks = album_tracks(&body, &uri, &mut report.albums)?;
            track_headers(session, username, &tracks, false, report).await?;
            return Ok(!tracks.is_empty());
        }
        if next.is_empty() {
            return Ok(false);
        }
        *cursor = next;
    }
    Ok(false) // A bounded scan is never a claim that the saved album library is empty.
}
fn finish(stats: &mut BranchReport, result: ProbeResult<bool>) {
    match result {
        Ok(qualified) => stats.outcome = if qualified { 1 } else { 2 },
        Err(failure) => {
            stats.outcome = 3;
            stats.failure_code = failure.code;
            stats.failure_kind = failure.kind;
        }
    }
}

/// Caller must bind `cancellation` to its active session/instance lifetime.
/// No stdout, file writes, UI state mutation, audio requests, or automatic startup.
pub async fn run(session: &Session, cancellation: &mut Cancellation) -> ProbeReport {
    let started = Instant::now();
    let mut report = ProbeReport {
        schema_version: 1,
        ..Default::default()
    };
    let username = Zeroizing::new(session.username());
    if !account::valid_native_username(&username) || session_matches(session, &username).is_err() {
        report.failure_code = 5;
        return report;
    }
    let operation = async {
        let result = playlists(session, &username, &mut report).await;
        finish(&mut report.playlists, result);
        let result = albums(session, &username, &mut report).await;
        finish(&mut report.albums, result);
    };
    report.failure_code = tokio::select! { biased;
        _ = cancellation.as_mut() => 1,
        result = tokio::time::timeout(Duration::from_secs(45), operation) => if result.is_ok() { 0 } else { 2 },
    };
    report.completed = report.failure_code == 0;
    report.elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    report
}

#[cfg(test)]
#[path = "library_probe_tests.rs"]
mod tests;
