// Discovery helpers share the library browser's validation, deadlines and view stack.
// Search is Spotify's own GraphQL "searchDesktop" (pathfinder), sent with the session's Login5 and client tokens;
// the older spclient searchview answers 400. It keeps only the first 20 hits per category (80 entries maximum).
const PATHFINDER: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
// searchDesktop persisted-query hashes from the open.spotify.com bundle, newest first. Spotify rotates them every
// few months; an unknown one answers 400/404/412 or PersistedQueryNotFound and the next is tried.
const SEARCH_HASHES: [&str; 4] = [
    "eef7cc54888d91bdd6802623477873caa3948ae173a0c34fd86827b267e94c03",
    "fcad5a3e0d5af727fb76966f06971c19cfa2275e6ff7671196753e008611873c",
    "3c9d3f60dac5dea3876b6db3f534192b1c1d90032c4233c1bbaba526db41eb31",
    "4801118d4a100f756e833d33984436a3899cff359c532f8fd3aaf174b60b3b49",
];
// A searchDesktop answer carries images and extra fields per hit: 20 per category fits well inside this.
const SEARCH_BODY: usize = 1024 * 1024;
fn search_body(query: &str, hash: &str) -> Result<Vec<u8>> {
    serde_json::to_vec(&serde_json::json!({
        "variables":{"searchTerm":query,"offset":0,"limit":ROWS,"numberOfTopResults":5,"includeAudiobooks":false,
            "includeArtistHasConcertsField":false,"includePreReleases":false,"includeLocalConcertsField":false,
            "includeAuthors":false},
        "operationName":"searchDesktop",
        "extensions":{"persistedQuery":{"version":1,"sha256Hash":hash}}
    }))
    .map_err(|_| fail(3))
}
fn persisted_query_missing(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body).ok().and_then(|v| v.get("errors").cloned())
        .and_then(|e| e.as_array().cloned()).is_some_and(|errors| errors.iter().any(|e| {
            e.get("message").and_then(|m| m.as_str()).is_some_and(|m| m.contains("PersistedQueryNotFound"))
        }))
}
// Opt-in (DISC_PLAYBACK_DIAGNOSTIC=1): which hash slot answered and how. Never the query, names, URIs or tokens.
fn search_diagnostic(slot: usize, status: u16, bytes: usize, outcome: &str) {
    if std::env::var_os("DISC_PLAYBACK_DIAGNOSTIC").as_deref() != Some(std::ffi::OsStr::new("1")) { return; }
    eprintln!("{}", serde_json::json!({"event":"disc_search_v1","slot":slot,"status":status,"bytes":bytes,"outcome":outcome}));
}
async fn pathfinder_post(session: &Session, body: Vec<u8>, status: &mut u16) -> Result<Bytes> {
    const PHASE: &str = "library_browser";
    let token = session.login5().auth_token().await.map_err(|e| Failure::core(PHASE, e))?;
    let client = session.spclient().client_token().await.map_err(|e| Failure::core(PHASE, e))?;
    let request = hyper::Request::builder()
        .method("POST")
        .uri(PATHFINDER)
        .header("Content-Length", body.len())
        .header("Accept", "application/json")
        .header("Content-Type", "application/json;charset=UTF-8")
        .header("Authorization", format!("{} {}", token.token_type, token.access_token))
        .header("client-token", client)
        .header("app-platform", "Win32_x86_64")
        .header("spotify-app-version", librespot_core::version::SPOTIFY_SEMANTIC_VERSION)
        .body(Bytes::from(body))
        .map_err(|_| fail(3))?;
    let response = session.http_client().request_fut(request).map_err(|e| Failure::core(PHASE, e))?
        .await.map_err(|_| fail(14))?;
    *status = response.status().as_u16();
    if response.status() != hyper::StatusCode::OK {
        return Err(fail(7));
    }
    use http_body_util::BodyExt;
    http_body_util::Limited::new(response.into_body(), SEARCH_BODY)
        .collect().await.map(|b| b.to_bytes()).map_err(|_| fail(8))
}
// One budgeted search: each known hash in turn, at most 10 s each, stopping at the first real answer.
async fn pathfinder_search(session: &Session, username: &str, query: &str, budget: &mut Budget) -> Result<Bytes> {
    session_matches(session, username)?;
    if budget.used == REQUESTS {
        return Err(limit());
    }
    budget.used += 1;
    let mut last = fail(7);
    for (slot, hash) in SEARCH_HASHES.iter().enumerate() {
        let mut status = 0;
        let body = search_body(query, hash)?;
        let result = tokio::time::timeout(Duration::from_secs(10), pathfinder_post(session, body, &mut status))
            .await
            .map_err(|_| fail(4))?;
        session_matches(session, username)?;
        match result {
            Ok(bytes) if persisted_query_missing(&bytes) => {
                search_diagnostic(slot, status, bytes.len(), "unknown_hash");
                last = fail(7);
            }
            Ok(bytes) => {
                search_diagnostic(slot, status, bytes.len(), "ok");
                return Ok(bytes);
            }
            Err(error) if matches!(status, 400 | 404 | 412) => {
                search_diagnostic(slot, status, 0, "refused");
                last = error;
            }
            Err(error) => {
                search_diagnostic(slot, status, 0, "failed");
                return Err(error);
            }
        }
    }
    Err(last)
}
// data.searchV2.{tracksV2,artists,albumsV2,playlists}.items[]: a track sits one level deeper (items[].item.data).
// Restricted, unavailable or malformed hits are skipped, never the whole search.
fn search_sections(body: &[u8]) -> Result<Vec<(Kind, Vec<Entry>)>> {
    if body.len() > SEARCH_BODY {
        return Err(limit());
    }
    let value: serde_json::Value = serde_json::from_slice(body).map_err(|_| fail(3))?;
    let results = value
        .pointer("/data/searchV2")
        .and_then(|v| v.as_object())
        .ok_or_else(|| fail(3))?;
    let mut sections = Vec::new();
    for (key, kind, entity) in [
        ("tracksV2", Kind::Tracks, "track"),
        ("artists", Kind::Artists, "artist"),
        ("albumsV2", Kind::Albums, "album"),
        ("playlists", Kind::Playlists, "playlist"),
    ] {
        let mut rows = Vec::new();
        if let Some(category) = results.get(key).filter(|v| !v.is_null()) {
            let items = category
                .get("items")
                .and_then(|v| v.as_array())
                .ok_or_else(|| fail(3))?;
            if items.len() > ROWS {
                return Err(limit());
            }
            let mut seen = HashSet::new();
            for item in items {
                let data = if entity == "track" { item.pointer("/item/data") } else { item.get("data") };
                let Some(data) = data else { continue };
                let typename = data.get("__typename").and_then(|v| v.as_str()).unwrap_or_default();
                if matches!(typename, "NotFound" | "RestrictedContent") {
                    continue;
                }
                let Some(raw) = data.get("uri").and_then(|v| v.as_str()) else { continue };
                let uri = if entity == "playlist" {
                    match playlist_uri(raw) {
                        Ok(Some(uri)) => uri,
                        _ => continue,
                    }
                } else {
                    if typed_id(raw, entity).is_err() {
                        continue;
                    }
                    raw.to_owned()
                };
                let name = if entity == "artist" { data.pointer("/profile/name") } else { data.get("name") };
                let Some(name) = name.and_then(|v| v.as_str()) else { continue };
                if !seen.insert(uri.clone()) {
                    continue;
                }
                let artist = match entity {
                    "artist" => None,
                    "playlist" => data.pointer("/ownerV2/data/name"),
                    _ => data.pointer("/artists/items/0/profile/name"),
                }
                .and_then(|v| v.as_str())
                .unwrap_or_default();
                rows.push(Entry {
                    owner: String::new(),
                    uri,
                    title: title(name, entity),
                    artist: text(artist, 96),
                    art: Default::default(),
                    duration_ms: None,
                });
            }
        }
        sections.push((kind, rows));
    }
    Ok(sections)
}
fn section_rows(sections: &[(Kind, Vec<Entry>)]) -> Vec<Entry> {
    sections
        .iter()
        .map(|(kind, _)| Entry {
            owner: String::new(),
            uri: String::new(),
            artist: String::new(),
            title: match kind {
                Kind::Tracks => "Top tracks",
                Kind::Artists => "Artists",
                Kind::Albums => "Albums",
                Kind::Playlists => "Playlists",
                _ => "Results",
            }
            .into(),
            art: Default::default(),
            duration_ms: None,
        })
        .collect()
}
fn artist_request(uri: &str) -> Result<Vec<u8>> {
    typed_id(uri, "artist")?;
    BatchedEntityRequest {
        entity_request: vec![EntityRequest {
            entity_uri: uri.into(),
            query: vec![ExtensionQuery {
                extension_kind: EnumOrUnknown::new(ExtensionKind::ARTIST_V4),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    }
    .write_to_bytes()
    .map_err(|_| fail(3))
}
fn artist_metadata(body: &[u8], uri: &str) -> Result<Artist> {
    let response: BatchedExtensionResponse = decode(body)?;
    if response.extended_metadata.len() != 1 {
        return Err(fail(3));
    }
    let array = &response.extended_metadata[0];
    if array.extension_kind.enum_value() != Ok(ExtensionKind::ARTIST_V4)
        || array.header.as_ref().map(|v| v.provider_error_status) != Some(200)
        || array.extension_data.len() != 1
    {
        return Err(fail(9));
    }
    let entity = &array.extension_data[0];
    if entity.entity_uri != uri || entity.header.as_ref().map(|v| v.status_code) != Some(200) {
        return Err(fail(9));
    }
    let any = entity.extension_data.as_ref().ok_or_else(|| fail(3))?;
    if any.type_url != format!("type.googleapis.com/{}", Artist::descriptor().full_name()) {
        return Err(fail(9));
    }
    let artist: Artist = decode(&any.value)?;
    if artist.gid.as_deref() != Some(typed_id(uri, "artist")?.to_raw().as_slice()) {
        return Err(fail(9));
    }
    Ok(artist)
}
fn metadata_uri(gid: Option<&[u8]>, kind: &str) -> Result<String> {
    let id = SpotifyId::from_raw(gid.ok_or_else(|| fail(3))?).map_err(|_| fail(9))?;
    if id.id == 0 {
        return Err(fail(9));
    }
    Ok(format!(
        "spotify:{kind}:{}",
        id.to_base62().map_err(|_| fail(9))?
    ))
}
fn artist_sections(artist: &Artist, country: &str) -> Result<Vec<(Kind, Vec<Entry>)>> {
    // Only the current market (or an explicitly worldwide group) is eligible.
    let top = artist
        .top_track
        .iter()
        .find(|g| g.country.as_deref() == Some(country))
        .or_else(|| {
            artist
                .top_track
                .iter()
                .find(|g| matches!(g.country.as_deref(), None | Some("")))
        });
    let mut tracks = Vec::new();
    if let Some(group) = top {
        if group.track.len() > ALBUM_TRACKS {
            return Err(limit());
        }
        for track in &group.track {
            tracks.push(Entry::bare(metadata_uri(track.gid.as_deref(), "track")?));
        }
    }
    let mut albums = Vec::new();
    let mut seen = HashSet::new();
    for group in artist
        .album_group
        .iter()
        .chain(&artist.single_group)
        .chain(&artist.compilation_group)
    {
        for album in &group.album {
            if albums.len() == ALBUM_TRACKS {
                return Err(limit());
            }
            let uri = metadata_uri(album.gid.as_deref(), "album")?;
            if !seen.insert(uri.clone()) {
                continue;
            }
            albums.push(Entry {
                owner: String::new(),
                uri,
                title: title(album.name.as_deref().unwrap_or_default(), "Album"),
                artist: text(artist.name.as_deref().unwrap_or_default(), 96),
                art: super::artwork::ImagePair::from_group(album.cover_group.as_ref()),
                duration_ms: None,
            });
        }
    }
    Ok(vec![(Kind::Tracks, tracks), (Kind::Albums, albums)])
}
impl Browser {
    pub fn recent(username: &str, history: &[CatalogRow]) -> Result<Self> {
        if !account::valid_native_username(username) || history.len() > 32 {
            return Err(limit());
        }
        let mut rows = Vec::new();
        for row in history {
            typed_id(&row.uri, "track")?;
            rows.push(Entry {
                owner: String::new(),
                uri: row.uri.clone(),
                title: text(&row.title, 128),
                artist: text(&row.artist, 96),
                duration_ms: row.duration_ms,
                art: row.art,
            });
        }
        let mut frame = Frame::new(
            Kind::Recent,
            String::new(),
            "Recently played on this DISC".into(),
        );
        frame.rows = rows.iter().take(ROWS).cloned().collect();
        frame.next.offset = frame.rows.len() as u32;
        frame.next.terminal = frame.rows.len() == rows.len();
        frame.inline = Some(rows);
        Ok(Self {
            username: Zeroizing::new(username.to_owned()),
            parents: Vec::new(),
            current: frame,
        })
    }
}

#[cfg(test)]
#[path = "discovery_tests.rs"]
mod discovery_tests;
