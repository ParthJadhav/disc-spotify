//! Bounded native catalog adapter. Cursor material remains private to the actor.
#[path = "catalog_paging.rs"]
pub mod paging;
#[path = "library_probe.rs"]
pub mod library_probe;
#[path = "library_browser.rs"]
pub mod library_browser;
#[path = "artwork.rs"]
pub mod artwork;
#[path="queue_provider.rs"]
pub mod queue_provider;
#[path="collection.rs"]
pub mod collection;
use crate::{Cancellation, Failure, Result, account, bounded};
use bytes::Bytes;
use http_body_util::{BodyExt, Limited};
use librespot_core::{session::Session, spotify_id::SpotifyId};
use librespot_protocol::{
    extended_metadata::{
        BatchedEntityRequest, BatchedExtensionResponse, EntityRequest, ExtensionQuery,
    },
    extension_kind::ExtensionKind,
    metadata::Track,
};
use protobuf::{EnumOrUnknown, Message, MessageFull};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use url::Url;
use zeroize::Zeroizing;

const MAX_BODY: usize = 64 * 1024;
const MAX_PAGES: usize = 64;
const MAX_TRACKS: usize = 256;
pub const ROWS: usize = 20;
pub const RESPONSE_MAX: usize = 32767;
#[cfg(any(test, feature = "qualification"))]
const SEARCH: &str = "Riders on the Storm The Doors";

#[derive(Clone)]
pub struct CatalogRow {
    pub art: artwork::ImagePair,
    pub uri: String,
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<u32>,
}
#[cfg(any(test, feature = "qualification"))]
pub struct CatalogRows {
    pub search: Vec<CatalogRow>,
    pub collection: Vec<CatalogRow>,
}

#[derive(Default)]
struct Stats {
    request_attempted: bool,
    http_status: u16,
    context_parsed: bool,
    context_identity_matched: bool,
    loading: bool,
    continuation_present: bool,
    rows_selected: u32,
    rows_hydrated: u32,
    metadata_request_attempted: bool,
    metadata_http_status: u16,
    metadata_identity_matched: bool,
    failure_cause: Option<&'static str>,
}
impl Stats {
    fn rejection(&mut self, cause: &'static str, phase: &'static str, kind: i32) -> Failure {
        self.failure_cause = Some(cause);
        fail(phase, kind)
    }
    fn diagnostic(&self, mode: &str, failure: &Failure) -> Value {
        json!({"event":"qualification_catalog_diagnostic","mode":mode,
            "phase":failure.phase,"cause":self.failure_cause.unwrap_or("other_error"),
            "kind":failure.kind,"http_status":if failure.phase=="catalog_metadata" {
                self.metadata_http_status
            } else {self.http_status}})
    }
    fn summary(&self, mode: &str, success: bool) -> Value {
        json!({"event":"qualification_catalog_summary","mode":mode,"success":success,
            "request_attempted":self.request_attempted,"http_status":self.http_status,
            "context_parsed":self.context_parsed,"context_identity_matched":self.context_identity_matched,
            "loading":self.loading,"continuation_present":self.continuation_present,
            "rows_selected":self.rows_selected,"rows_hydrated":self.rows_hydrated,
            "metadata_request_attempted":self.metadata_request_attempted,
            "metadata_http_status":self.metadata_http_status,
            "metadata_identity_matched":self.metadata_identity_matched,"requested_rows":ROWS,
            "account_content_exposed":false,"paging_qualified":false,"audio_files_requested":false,
            "audio_keys_requested":false,"pcm_requested":false,"hardware_actions":0})
    }
}

#[derive(Clone, Deserialize)]
struct Context {
    uri: Option<String>,
    #[serde(default)]
    pages: Vec<Page>,
    loading: Option<bool>,
}
#[derive(Clone, Deserialize)]
struct Page {
    #[serde(alias = "pageUrl")]
    page_url: Option<String>,
    #[serde(alias = "nextPageUrl")]
    next_page_url: Option<String>,
    #[serde(default)]
    tracks: Vec<ContextTrack>,
    loading: Option<bool>,
}
#[derive(Clone, Deserialize)]
struct ContextTrack {
    uri: Option<String>,
    gid: Option<String>,
}

fn fail(phase: &'static str, kind: i32) -> Failure {
    Failure::new(phase, kind)
}

// Encode raw query/name bytes once, before assembling the fixed Spotify URI.
// The qualification gate requires an exact echo; service normalization is unproven.
fn component(raw: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::new();
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 15) as usize] as char);
            }
        }
    }
    out
}

fn base(raw: &str, phase: &'static str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| fail(phase, 3))?;
    if url.scheme() != "https"
        || !url
            .host_str()
            .is_some_and(|host| host.ends_with(".spotify.com"))
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(fail(phase, 9));
    }
    Ok(url)
}

fn context_url(raw: &str, context: &str, phase: &'static str) -> Result<Url> {
    let mut url = base(raw, phase)?;
    url.set_path(&format!("/context-resolve/v1/{context}"));
    Ok(url)
}

fn identity(uri: &str, phase: &'static str) -> Result<SpotifyId> {
    let id = uri
        .strip_prefix("spotify:track:")
        .ok_or_else(|| fail(phase, 3))?;
    if id.len() != 22 || !id.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(fail(phase, 3));
    }
    let parsed = SpotifyId::from_base62(id).map_err(|_| fail(phase, 3))?;
    if parsed.id == 0 {
        return Err(fail(phase, 9));
    }
    if parsed.to_base62().map_err(|_| fail(phase, 3))? != id {
        return Err(fail(phase, 9));
    }
    Ok(parsed)
}

fn gid(raw: &str, phase: &'static str) -> Result<Vec<u8>> {
    // Protobuf JSON permits standard or URL-safe alphabet, with or without padding.
    if !matches!(raw.len(), 22 | 24) {
        return Err(fail(phase, 3));
    }
    let normal = raw.replace('-', "+").replace('_', "/");
    let padded = format!("{}==", normal.trim_end_matches('='));
    let decoded = openssl::base64::decode_block(&padded).map_err(|_| fail(phase, 3))?;
    if decoded.len() != 16
        || decoded.iter().all(|byte| *byte == 0)
        || openssl::base64::encode_block(&decoded).trim_end_matches('=')
            != normal.trim_end_matches('=')
        || (raw.len() == 24 && !raw.ends_with("=="))
    {
        return Err(fail(phase, 3));
    }
    Ok(decoded)
}

fn parse_context(
    body: &[u8],
    expected: &str,
    phase: &'static str,
    stats: &mut Stats,
) -> Result<Vec<String>> {
    if body.len() > MAX_BODY {
        return Err(fail(phase, 8));
    }
    let context: Context = serde_json::from_slice(body).map_err(|_| fail(phase, 3))?;
    stats.context_parsed = true;
    match context.uri.as_deref() {
        None | Some("") => return Err(stats.rejection("missing_context_uri", phase, 9)),
        Some(value) if value != expected => {
            return Err(stats.rejection("context_uri_mismatch", phase, 9));
        }
        _ => (),
    }
    stats.context_identity_matched = true;
    if context.pages.len() > MAX_PAGES {
        return Err(fail(phase, 8));
    }
    stats.loading = context.loading == Some(true);
    let mut count = 0;
    let mut seen = HashSet::new();
    let mut selected = Vec::new();
    for page in context.pages {
        stats.loading |= page.loading == Some(true);
        stats.continuation_present |= page.page_url.as_ref().is_some_and(|s| !s.is_empty())
            || page.next_page_url.as_ref().is_some_and(|s| !s.is_empty());
        count += page.tracks.len();
        if count > MAX_TRACKS {
            return Err(fail(phase, 8));
        }
        for track in page.tracks {
            let uri = track.uri.ok_or_else(|| fail(phase, 3))?;
            if !uri.starts_with("spotify:track:") {
                // Episodes or other non-track rows cannot become selectable tracks.
                if uri.len() > 256
                    || !uri.starts_with("spotify:")
                    || uri.chars().any(char::is_control)
                {
                    return Err(fail(phase, 3));
                }
                continue;
            }
            let id = identity(&uri, phase)?;
            if let Some(raw) = track.gid {
                if gid(&raw, phase)? != id.to_raw() {
                    return Err(fail(phase, 9));
                }
            }
            if !seen.insert(uri.clone()) {
                return Err(fail(phase, 9));
            }
            if selected.len() < ROWS {
                selected.push(uri);
            }
        }
    }
    stats.rows_selected = selected.len() as u32;
    Ok(selected)
}

fn text(raw: &str, limit: usize) -> String {
    let mut out = String::new();
    for character in raw.chars().filter(|character| !character.is_control()) {
        if out.len() + character.len_utf8() > limit {
            break;
        }
        out.push(character);
    }
    out
}

const METADATA_BATCH: usize = 100;
fn metadata_limit(count: usize) -> usize { MAX_BODY * count.div_ceil(ROWS).clamp(1, METADATA_BATCH / ROWS) }
fn metadata_body(uris: &[String]) -> Result<Vec<u8>> {
    if uris.is_empty() || uris.len() > METADATA_BATCH {
        return Err(fail("catalog_metadata", 3));
    }
    let mut seen = HashSet::new();
    let entity_request = uris
        .iter()
        .map(|uri| {
            identity(uri, "catalog_metadata")?;
            if !seen.insert(uri) {
                return Err(fail("catalog_metadata", 9));
            }
            Ok(EntityRequest {
                entity_uri: uri.clone(),
                query: vec![ExtensionQuery {
                    extension_kind: EnumOrUnknown::new(ExtensionKind::TRACK_V4),
                    ..Default::default()
                }],
                ..Default::default()
            })
        })
        .collect::<Result<Vec<_>>>()?;
    BatchedEntityRequest {
        entity_request,
        ..Default::default()
    }
    .write_to_bytes()
    .map_err(|_| fail("catalog_metadata", 3))
}

// Missing, malformed and excessive provider durations remain unavailable.
fn track_duration_ms(duration: Option<i32>) -> Option<u32> {
    duration.filter(|value| (1..=86_400_000).contains(value)).map(|value| value as u32)
}

fn hydrate(body: &[u8], uris: &[String], stats: &mut Stats) -> Result<Vec<CatalogRow>> {
    let phase = "catalog_metadata";
    if body.len() > metadata_limit(uris.len()) || uris.len() > METADATA_BATCH || uris.is_empty() {
        return Err(fail(phase, 8));
    }
    let response = BatchedExtensionResponse::parse_from_bytes(body).map_err(|_| fail(phase, 3))?;
    if response.extended_metadata.len() != 1 {
        return Err(fail(phase, 3));
    }
    let array = &response.extended_metadata[0];
    if array.extension_kind.enum_value() != Ok(ExtensionKind::TRACK_V4)
        || array
            .header
            .as_ref()
            .map(|header| header.provider_error_status)
            != Some(200)
        || array.extension_data.len() != uris.len()
    {
        return Err(fail(phase, 7));
    }
    let requested = uris
        .iter()
        .map(|uri| Ok((uri.as_str(), identity(uri, phase)?)))
        .collect::<Result<HashMap<_, _>>>()?;
    if requested.len() != uris.len() {
        return Err(fail(phase, 9));
    }
    let mut rows = HashMap::new();
    for entity in &array.extension_data {
        if entity.header.as_ref().map(|header| header.status_code) != Some(200) {
            return Err(fail(phase, 7));
        }
        let id = requested
            .get(entity.entity_uri.as_str())
            .ok_or_else(|| fail(phase, 9))?;
        let any = entity
            .extension_data
            .as_ref()
            .ok_or_else(|| fail(phase, 3))?;
        if any.type_url.is_empty() {
            return Err(stats.rejection("type_url_missing", phase, 9));
        }
        if any.type_url != format!("type.googleapis.com/{}", Track::descriptor().full_name()) {
            return Err(stats.rejection("type_url_mismatch", phase, 9));
        }
        let track = Track::parse_from_bytes(&any.value).map_err(|_| fail(phase, 3))?;
        if track.gid.as_deref() != Some(id.to_raw().as_slice()) {
            return Err(fail(phase, 9));
        }
        let row = CatalogRow {
            art: artwork::ImagePair::from_group(track.album.as_ref().and_then(|a|a.cover_group.as_ref())),
            duration_ms: track_duration_ms(track.duration),
            uri: entity.entity_uri.clone(),
            title: text(track.name.as_deref().unwrap_or_default(), 128),
            artist: text(
                track
                    .artist
                    .first()
                    .and_then(|artist| artist.name.as_deref())
                    .unwrap_or_default(),
                96,
            ),
        };
        if rows.insert(entity.entity_uri.as_str(), row).is_some() {
            return Err(fail(phase, 9));
        }
    }
    let rows = uris
        .iter()
        .map(|uri| rows.remove(uri.as_str()).ok_or_else(|| fail(phase, 9)))
        .collect::<Result<Vec<_>>>()?;
    stats.rows_hydrated = rows.len() as u32;
    stats.metadata_identity_matched = true;
    Ok(rows)
}

enum RequestMedia { Json, Protobuf, ProtobufJson, Collection }
impl RequestMedia {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Json => "application/json",
            Self::Protobuf | Self::ProtobufJson => "application/x-protobuf",
            Self::Collection => "application/vnd.collection-v2.spotify.proto",
        }
    }
}

async fn request(
    session: &Session,
    url: Url,
    body: Option<Vec<u8>>,
    phase: &'static str,
    attempted: &mut bool,
    status: &mut u16,
) -> Result<Bytes> {
    let media = if body.is_some() { RequestMedia::Protobuf } else { RequestMedia::Json };
    request_media(session, url, body, media, phase, attempted, status).await
}

async fn request_media(
    session: &Session,
    url: Url,
    body: Option<Vec<u8>>,
    media: RequestMedia,
    phase: &'static str,
    attempted: &mut bool,
    status: &mut u16,
) -> Result<Bytes> {
    request_media_bounded(session, url, body, media, phase, attempted, status, MAX_BODY).await
}
async fn request_media_bounded(
    session: &Session,
    url: Url,
    body: Option<Vec<u8>>,
    media: RequestMedia,
    phase: &'static str,
    attempted: &mut bool,
    status: &mut u16,
    response_limit: usize,
) -> Result<Bytes> {
    let token = session
        .login5()
        .auth_token()
        .await
        .map_err(|error| Failure::core(phase, error))?;
    let client = session
        .spclient()
        .client_token()
        .await
        .map_err(|error| Failure::core(phase, error))?;
    let post = body.is_some();
    let body = body.unwrap_or_default();
    let request = hyper::Request::builder()
        .method(if post { "POST" } else { "GET" })
        .uri(url.as_str())
        .header("Content-Length", body.len())
        .header("Accept", if matches!(media,RequestMedia::ProtobufJson){"application/json"}else{media.as_str()})
        .header("Content-Type", media.as_str())
        .header(
            "Authorization",
            format!("{} {}", token.token_type, token.access_token),
        )
        .header("client-token", client)
        .body(Bytes::from(body))
        .map_err(|_| fail(phase, 3))?;
    let response = session
        .http_client()
        .request_fut(request)
        .map_err(|error| Failure::core(phase, error))?;
    *attempted = true;
    let response = response.await.map_err(|_| fail(phase, 14))?;
    let numeric = response.status().as_u16();
    if !(100..=599).contains(&numeric) {
        return Err(fail(phase, 3));
    }
    *status = numeric;
    if response.status() != hyper::StatusCode::OK {
        return Err(fail(phase, 7));
    }
    Limited::new(response.into_body(), response_limit)
        .collect()
        .await
        .map(|body| body.to_bytes())
        .map_err(|_| fail(phase, 8))
}

async fn context_request(
    session: &Session,
    context: &str,
    phase: &'static str,
    stats: &mut Stats,
) -> Result<Vec<String>> {
    let raw = session
        .spclient()
        .base_url()
        .await
        .map_err(|error| Failure::core(phase, error))?;
    let body = request(
        session,
        context_url(&raw, context, phase)?,
        None,
        phase,
        &mut stats.request_attempted,
        &mut stats.http_status,
    )
    .await?;
    parse_context(&body, context, phase, stats)
}

async fn metadata_request(
    session: &Session,
    uris: &[String],
    stats: &mut Stats,
) -> Result<Vec<CatalogRow>> {
    let phase = "catalog_metadata";
    let raw = session
        .spclient()
        .base_url()
        .await
        .map_err(|error| Failure::core(phase, error))?;
    let mut url = base(&raw, phase)?;
    let country = session.country();
    if country.len() > 2 || !country.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Err(fail(phase, 9));
    }
    url.set_path("/extended-metadata/v0/extended-metadata");
    url.query_pairs_mut()
        .append_pair("product", "0")
        .append_pair("country", &country)
        .append_pair("salt", &rand::rng().next_u32().to_string());
    let body = request_media_bounded(
        session,
        url,
        Some(metadata_body(uris)?),
        RequestMedia::Protobuf,
        phase,
        &mut stats.metadata_request_attempted,
        &mut stats.metadata_http_status,
        metadata_limit(uris.len()),
    )
    .await?;
    hydrate(&body, uris, stats)
}

#[cfg(any(test, feature = "qualification"))]
async fn one(
    session: &Session,
    mode: &str,
    context: &str,
    cancellation: &mut Cancellation,
) -> Result<Vec<CatalogRow>> {
    one_inner(session, mode, context, cancellation, true).await
}

async fn one_inner(
    session: &Session,
    mode: &str,
    context: &str,
    cancellation: &mut Cancellation,
    emit: bool,
) -> Result<Vec<CatalogRow>> {
    let phase = if mode == "search" {
        "catalog_search"
    } else {
        "catalog_collection"
    };
    let mut stats = Stats::default();
    let result = async {
        let selected = bounded(
            phase,
            10,
            context_request(session, context, phase, &mut stats),
            cancellation,
        )
        .await?;
        qualify_context(mode, &mut stats)?;
        if selected.is_empty() {
            return Ok(Vec::new());
        }
        bounded(
            "catalog_metadata",
            10,
            metadata_request(session, &selected, &mut stats),
            cancellation,
        )
        .await
    }
    .await;
    if emit {
        if let Err(failure) = &result {
            librespot_core::disc_println!("{}", stats.diagnostic(mode, failure));
        }
        librespot_core::disc_println!("{}", stats.summary(mode, result.is_ok()));
    }
    result
}

fn qualify_context(mode: &str, stats: &mut Stats) -> Result<()> {
    let phase = if mode == "search" {
        "catalog_search"
    } else {
        "catalog_collection"
    };
    if stats.loading {
        return Err(stats.rejection("context_loading", phase, 9));
    }
    if mode == "search" && stats.rows_selected == 0 {
        return Err(stats.rejection("search_empty", phase, 9));
    }
    if mode == "collection" && stats.rows_selected == 0 && stats.continuation_present {
        return Err(stats.rejection("incomplete_empty_collection", phase, 9));
    }
    Ok(())
}

#[cfg(any(test, feature = "qualification"))]
pub async fn probe(session: &Session, cancellation: &mut Cancellation) -> Result<CatalogRows> {
    let username = Zeroizing::new(session.username());
    if !account::valid_native_username(&username) {
        return Err(fail("catalog_collection", 9));
    }
    let search = one(
        session,
        "search",
        &format!("spotify:search:{}", component(SEARCH)),
        cancellation,
    )
    .await?;
    let collection = one(
        session,
        "collection",
        &format!("spotify:user:{}:collection", component(&username)),
        cancellation,
    )
    .await?;
    Ok(CatalogRows { search, collection })
}

pub async fn search(
    session: &Session,
    query: &str,
    cancellation: &mut Cancellation,
) -> Result<Vec<CatalogRow>> {
    if query.trim().is_empty() || query.len() > 96 || query.chars().any(char::is_control) {
        return Err(fail("catalog_search", 3));
    }
    one_inner(
        session,
        "search",
        &format!("spotify:search:{}", component(query)),
        cancellation,
        false,
    )
    .await
}

pub async fn collection(
    session: &Session,
    cancellation: &mut Cancellation,
) -> Result<Vec<CatalogRow>> {
    let username = Zeroizing::new(session.username());
    if !account::valid_native_username(&username) {
        return Err(fail("catalog_collection", 9));
    }
    one_inner(
        session,
        "collection",
        &format!("spotify:user:{}:collection", component(&username)),
        cancellation,
        false,
    )
    .await
}

pub(super) fn valid_track(uri: &str) -> bool {
    identity(uri, "metadata").is_ok()
}

#[cfg(any(test, feature = "qualification"))]
pub fn fixture_checks() -> Result<u32> {
    use librespot_protocol::{
        entity_extension_data::{EntityExtensionData, EntityExtensionDataHeader},
        extended_metadata::{EntityExtensionDataArray, EntityExtensionDataArrayHeader},
        metadata::Artist,
    };
    use protobuf::{MessageField, well_known_types::any::Any};
    let phase = "catalog_fixture";
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<()> {
        if !passed {
            return Err(fail(phase, 13));
        }
        checks += 1;
        Ok(())
    };
    let expected = format!("spotify:search:{}", component(SEARCH));
    let uri = "spotify:track:14XWXWv5FoCbFzLksawpEe".to_owned();
    let second = "spotify:track:4cOdK2wGLETKBW3PvgPWqT".to_owned();
    let id = identity(&uri, phase)?;
    let parse = |value: Value| -> Result<(Vec<String>, Stats)> {
        let mut stats = Stats::default();
        let rows = parse_context(
            &serde_json::to_vec(&value).map_err(|_| fail(phase, 3))?,
            &expected,
            phase,
            &mut stats,
        )?;
        Ok((rows, stats))
    };
    let good = json!({"uri":expected,"pages":[{"tracks":[{"uri":uri,"gid":openssl::base64::encode_block(&id.to_raw())}]}]});
    check(parse(good.clone())?.0 == [uri.clone()])?;
    check(parse(good.clone())?.1.context_identity_matched)?;
    for bad in [
        "spotify:track:",
        "spotify:track:14XWXWv5FoCbFzLksawpE",
        "spotify:track:14XWXWv5FoCbFzLksawpE!",
        "spotify:track:ZZZZZZZZZZZZZZZZZZZZZZ",
        "spotify:track:0000000000000000000000",
        "spotify:episode:14XWXWv5FoCbFzLksawpEe",
    ] {
        check(identity(bad, phase).is_err())?;
    }
    check(identity(&uri, phase)?.to_raw() == id.to_raw())?;
    for raw in [
        openssl::base64::encode_block(&id.to_raw()),
        openssl::base64::encode_block(&id.to_raw())
            .trim_end_matches('=')
            .to_owned(),
        openssl::base64::encode_block(&id.to_raw())
            .replace('+', "-")
            .replace('/', "_"),
    ] {
        check(gid(&raw, phase)? == id.to_raw())?;
    }
    for bad in [
        "",
        "abcdefghijklmnop",
        "AAAAAAAAAAAAAAAAAAAAAA=",
        "AAAAAAAAAAAAAAAAAAAAAA=A",
        "!!!!!!!!!!!!!!!!!!!!!!==",
        "AAAAAAAAAAAAAAAAAAAAAA==",
    ] {
        check(gid(bad, phase).is_err())?;
    }
    let mut wrong = good.clone();
    wrong["pages"][0]["tracks"][0]["gid"] = json!(openssl::base64::encode_block(&[0x12; 16]));
    check(parse(wrong).is_err())?;
    let mut wrong = good.clone();
    wrong["uri"] = json!("spotify:search:other");
    check(parse(wrong).is_err())?;
    let mut wrong = good.clone();
    wrong
        .as_object_mut()
        .ok_or_else(|| fail(phase, 13))?
        .remove("uri");
    check(parse(wrong).is_err())?;
    let mut wrong = good.clone();
    wrong["pages"][0]["tracks"] = json!([{"uri":uri},{"uri":uri}]);
    check(parse(wrong).is_err())?;
    check(parse(json!({"uri":expected,"pages":[]}))?.0.is_empty())?;
    let (_, mut empty) = parse(
        json!({"uri":expected,"loading":true,"pages":[{"loading":true,"nextPageUrl":"https://untrusted.invalid/not-fetched","tracks":[]}]}),
    )?;
    check(empty.loading && empty.continuation_present && empty.rows_selected == 0)?;
    check(qualify_context("collection", &mut empty).is_err())?;
    check(empty.failure_cause == Some("context_loading"))?;
    let (_, mut ready_search) = parse(good.clone())?;
    check(qualify_context("search", &mut ready_search).is_ok())?;
    let (_, mut empty_collection) = parse(json!({"uri":expected,"pages":[]}))?;
    check(qualify_context("collection", &mut empty_collection).is_ok())?;
    check(qualify_context("search", &mut empty_collection).is_err())?;
    check(empty_collection.failure_cause == Some("search_empty"))?;
    let (_, mut incomplete_collection) =
        parse(json!({"uri":expected,"pages":[{"next_page_url":"never-followed","tracks":[]}]}))?;
    check(qualify_context("collection", &mut incomplete_collection).is_err())?;
    check(incomplete_collection.failure_cause == Some("incomplete_empty_collection"))?;
    let mut loading_search = good.clone();
    loading_search["loading"] = json!(true);
    let (_, mut loading_search) = parse(loading_search)?;
    check(qualify_context("search", &mut loading_search).is_err())?;
    check(
        parse(json!({"uri":expected,"pages":[{"page_url":"memory-only","tracks":[{"uri":uri}]}]}))?
            .1
            .continuation_present,
    )?;
    check(parse(json!({"uri":expected,"pages":[{"tracks":[{"uri":"spotify:episode:14XWXWv5FoCbFzLksawpEe"},{"uri":uri}]}]}))?.0 == [uri.clone()])?;
    for field in ["uri", "loading", "pages"] {
        let duplicated = format!(
            "{{\"uri\":{},\"{field}\":null,\"{field}\":null}}",
            serde_json::to_string(&expected).map_err(|_| fail(phase, 3))?
        );
        check(
            parse_context(
                duplicated.as_bytes(),
                &expected,
                phase,
                &mut Stats::default(),
            )
            .is_err(),
        )?;
    }
    for (a, b) in [("pageUrl", "page_url"), ("nextPageUrl", "next_page_url")] {
        let duplicated = format!(
            "{{\"uri\":{},\"pages\":[{{\"{a}\":\"a\",\"{b}\":\"b\"}}]}}",
            serde_json::to_string(&expected).map_err(|_| fail(phase, 3))?
        );
        check(
            parse_context(
                duplicated.as_bytes(),
                &expected,
                phase,
                &mut Stats::default(),
            )
            .is_err(),
        )?;
    }
    check(parse(json!({"uri":expected,"pages":vec![json!({});MAX_PAGES]})).is_ok())?;
    check(parse(json!({"uri":expected,"pages":vec![json!({});MAX_PAGES+1]})).is_err())?;
    // Non-track rows still count against scanning/allocation bounds.
    check(parse(json!({"uri":expected,"pages":[{"tracks":vec![json!({"uri":"spotify:episode:x"});MAX_TRACKS]}]})).is_ok())?;
    check(parse(json!({"uri":expected,"pages":[{"tracks":vec![json!({"uri":"spotify:episode:x"});MAX_TRACKS+1]}]})).is_err())?;
    check(
        parse_context(
            &vec![b' '; MAX_BODY + 1],
            &expected,
            phase,
            &mut Stats::default(),
        )
        .is_err(),
    )?;
    let six = (1u128..=ROWS as u128+1)
        .map(|id| {
            Ok(format!(
                "spotify:track:{}",
                SpotifyId { id }.to_base62().map_err(|_| fail(phase, 3))?
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    check(parse(json!({"uri":expected,"pages":[{"tracks":six.iter().map(|uri| json!({"uri":uri})).collect::<Vec<_>>()}]}))?.0 == six[..ROWS])?;
    check(component("a/b?c#d%+ e") == "a%2Fb%3Fc%23d%25%2B+e")?;
    check(component("user:é/ ?+#%") == "user%3A%C3%A9%2F+%3F%2B%23%25")?;
    let url = context_url(
        "https://api.spotify.com/",
        "spotify:search:a%2Fb%3Fc%23d%25%2B+e",
        phase,
    )?;
    check(
        url.path() == "/context-resolve/v1/spotify:search:a%2Fb%3Fc%23d%25%2B+e"
            && url.query().is_none()
            && url.fragment().is_none(),
    )?;
    for invalid in [
        "http://api.spotify.com/",
        "https://spotify.com/",
        "https://api.spotify.com.attacker.invalid/",
        "https://user@api.spotify.com/",
        "https://api.spotify.com:444/",
        "https://api.spotify.com/path",
        "https://api.spotify.com/?x=1",
        "https://api.spotify.com/#x",
    ] {
        check(base(invalid, phase).is_err())?;
    }
    check(text("a\u{0000}\n\r\t中🙂b", 8) == "a中🙂")?;
    check(text(&"中".repeat(100), 128).len() == 126)?;
    check(text(&"🙂".repeat(100), 96).len() == 96)?;
    check(metadata_body(&[]).is_err())?;
    check(metadata_body(&[uri.clone(), uri.clone()]).is_err())?;
    let requested = vec![uri.clone(), second.clone()];
    let request = BatchedEntityRequest::parse_from_bytes(&metadata_body(&requested)?)
        .map_err(|_| fail(phase, 3))?;
    check(
        request.entity_request.len() == 2
            && request.entity_request.iter().all(|entity| {
                entity.query.len() == 1
                    && entity.query[0].extension_kind.enum_value() == Ok(ExtensionKind::TRACK_V4)
            }),
    )?;
    let entity = |uri: &str| -> Result<EntityExtensionData> {
        let track = Track {
            gid: Some(identity(uri, phase)?.to_raw().to_vec()),
            name: Some("Title\n中".repeat(100)),
            artist: vec![Artist {
                name: Some("Artist\t🙂".repeat(100)),
                ..Default::default()
            }],
            ..Default::default()
        };
        Ok(EntityExtensionData {
            entity_uri: uri.to_owned(),
            header: MessageField::some(EntityExtensionDataHeader {
                status_code: 200,
                ..Default::default()
            }),
            extension_data: MessageField::some(Any {
                type_url: format!("type.googleapis.com/{}", Track::descriptor().full_name()),
                value: track.write_to_bytes().map_err(|_| fail(phase, 3))?,
                ..Default::default()
            }),
            ..Default::default()
        })
    };
    let good_response = BatchedExtensionResponse {
        extended_metadata: vec![EntityExtensionDataArray {
            extension_kind: EnumOrUnknown::new(ExtensionKind::TRACK_V4),
            header: MessageField::some(EntityExtensionDataArrayHeader {
                provider_error_status: 200,
                ..Default::default()
            }),
            extension_data: vec![entity(&second)?, entity(&uri)?],
            ..Default::default()
        }],
        ..Default::default()
    };
    let decode = |response: &BatchedExtensionResponse| -> Result<(Vec<CatalogRow>, Stats)> {
        let mut stats = Stats::default();
        let rows = hydrate(
            &response.write_to_bytes().map_err(|_| fail(phase, 3))?,
            &requested,
            &mut stats,
        )?;
        Ok((rows, stats))
    };
    let (rows, stats) = decode(&good_response)?;
    check(
        rows.iter().map(|row| row.uri.clone()).collect::<Vec<_>>() == requested
            && stats.rows_hydrated == 2
            && stats.metadata_identity_matched,
    )?;
    check(rows.iter().all(|row| {
        row.title.len() <= 128
            && row.artist.len() <= 96
            && !row.title.chars().any(char::is_control)
            && !row.artist.chars().any(char::is_control)
    }))?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(phase, 13))?
        .type_url
        .clear();
    check(decode(&changed).is_err())?;
    let mut missing_type = Stats::default();
    let error = hydrate(
        &changed.write_to_bytes().map_err(|_| fail(phase, 3))?,
        &requested,
        &mut missing_type,
    )
    .err()
    .ok_or_else(|| fail(phase, 13))?;
    check(missing_type.failure_cause == Some("type_url_missing"))?;
    check(
        missing_type.diagnostic("search", &error)
            == json!({"event":"qualification_catalog_diagnostic",
        "mode":"search","phase":"catalog_metadata","cause":"type_url_missing","kind":9,"http_status":0}),
    )?;
    let mut changed = good_response.clone();
    changed
        .extended_metadata
        .push(changed.extended_metadata[0].clone());
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].extension_kind = EnumOrUnknown::new(ExtensionKind::AUDIO_FILES);
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].header = MessageField::none();
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0]
        .header
        .as_mut()
        .ok_or_else(|| fail(phase, 13))?
        .provider_error_status = 403;
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].extension_data[0].header = MessageField::none();
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].extension_data[0]
        .header
        .as_mut()
        .ok_or_else(|| fail(phase, 13))?
        .status_code = 404;
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].extension_data[0].entity_uri =
        "spotify:track:4GNcXTGWmnZ3ySrqvol3o4".into();
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].extension_data[0] =
        changed.extended_metadata[0].extension_data[1].clone();
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].extension_data.pop();
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].extension_data[0].extension_data = MessageField::none();
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(phase, 13))?
        .type_url = "type.googleapis.com/invalid".into();
    check(decode(&changed).is_err())?;
    let mut changed = good_response.clone();
    changed.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(phase, 13))?
        .value = vec![0xff];
    check(decode(&changed).is_err())?;
    for raw_gid in [None, Some(vec![1; 15]), Some(id.to_raw().to_vec())] {
        let mut changed = good_response.clone();
        changed.extended_metadata[0].extension_data[0]
            .extension_data
            .as_mut()
            .ok_or_else(|| fail(phase, 13))?
            .value = Track {
            gid: raw_gid,
            ..Default::default()
        }
        .write_to_bytes()
        .map_err(|_| fail(phase, 3))?;
        check(decode(&changed).is_err())?;
    }
    check(hydrate(&vec![0; MAX_BODY + 1], &requested, &mut Stats::default()).is_err())?;
    for (value, cause) in [
        (json!({"pages":[]}), "missing_context_uri"),
        (
            json!({"uri":"spotify:search:DIAGNOSTIC-SECRET-MARKER","pages":[]}),
            "context_uri_mismatch",
        ),
    ] {
        let mut stats = Stats::default();
        let error = parse_context(
            &serde_json::to_vec(&value).map_err(|_| fail(phase, 3))?,
            &expected,
            "catalog_search",
            &mut stats,
        )
        .err()
        .ok_or_else(|| fail(phase, 13))?;
        check(stats.failure_cause == Some(cause))?;
        let public = stats.diagnostic("search", &error);
        check(
            public.as_object().is_some_and(|fields| fields.len() == 6)
                && !public.to_string().contains("DIAGNOSTIC-SECRET-MARKER")
                && public["cause"] == cause
                && public["kind"] == 9,
        )?;
    }
    let other = Stats {
        http_status: 403,
        ..Default::default()
    };
    check(
        other.diagnostic("collection", &fail("catalog_collection", 7))
            == json!({
        "event":"qualification_catalog_diagnostic","mode":"collection","phase":"catalog_collection",
        "cause":"other_error","kind":7,"http_status":403}),
    )?;
    let mut wrong_type = good_response.clone();
    wrong_type.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(phase, 13))?
        .type_url = "type.googleapis.com/DIAGNOSTIC-SECRET-MARKER".into();
    let mut stats = Stats::default();
    let error = hydrate(
        &wrong_type.write_to_bytes().map_err(|_| fail(phase, 3))?,
        &requested,
        &mut stats,
    )
    .err()
    .ok_or_else(|| fail(phase, 13))?;
    check(
        stats.failure_cause == Some("type_url_mismatch")
            && !stats
                .diagnostic("collection", &error)
                .to_string()
                .contains("DIAGNOSTIC-SECRET-MARKER"),
    )?;
    Ok(checks)
}

#[cfg(test)]
mod duration_tests {
    use super::*;
    #[test]
    fn hydrated_duration_comes_from_identity_checked_provider_track() {
        use librespot_protocol::{entity_extension_data::{EntityExtensionData,EntityExtensionDataHeader},
            extended_metadata::{EntityExtensionDataArray,EntityExtensionDataArrayHeader}};
        use protobuf::{MessageField,well_known_types::any::Any};
        let uri="spotify:track:14XWXWv5FoCbFzLksawpEe".to_owned();
        let id=identity(&uri,"catalog_fixture").unwrap_or_else(|_| panic!("duration fixture identity"));
        for duration in [None,Some(-1),Some(0),Some(29_000),Some(86_400_001)] {
            let track=Track {gid:Some(id.to_raw().to_vec()),duration,..Default::default()};
            let response=BatchedExtensionResponse {extended_metadata:vec![EntityExtensionDataArray {
                extension_kind:ExtensionKind::TRACK_V4.into(),
                header:MessageField::some(EntityExtensionDataArrayHeader {provider_error_status:200,..Default::default()}),
                extension_data:vec![EntityExtensionData {entity_uri:uri.clone(),
                    header:MessageField::some(EntityExtensionDataHeader {status_code:200,..Default::default()}),
                    extension_data:MessageField::some(Any {type_url:format!("type.googleapis.com/{}",Track::descriptor().full_name()),
                        value:track.write_to_bytes().unwrap(),..Default::default()}),..Default::default()}],..Default::default()}],..Default::default()};
            let rows=hydrate(&response.write_to_bytes().unwrap(),&[uri.clone()],&mut Stats::default()).unwrap_or_else(|_| panic!("duration fixture hydration"));
            assert_eq!(rows[0].duration_ms,track_duration_ms(duration));
            assert_eq!(rows[0].uri,uri);
        }
    }
    #[test]
    fn provider_duration_is_optional_positive_bounded() {
        for value in [None, Some(i32::MIN), Some(-1), Some(0), Some(86_400_001), Some(i32::MAX)] {
            assert_eq!(track_duration_ms(value), None);
        }
        for value in [1, 30_000, 86_400_000] {
            assert_eq!(track_duration_ms(Some(value)), Some(value as u32));
        }
    }
}

#[path="lyrics.rs"]
pub mod lyrics;
