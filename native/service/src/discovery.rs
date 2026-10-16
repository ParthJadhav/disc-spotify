// Discovery helpers share the library browser's validation, deadlines and view stack.
// Search retains only the provider's first 20 hits per category (80 entries maximum).
fn search_sections(body: &[u8]) -> Result<Vec<(Kind, Vec<Entry>)>> {
    if body.len() > MAX_BODY {
        return Err(limit());
    }
    let value: serde_json::Value = serde_json::from_slice(body).map_err(|_| fail(3))?;
    let results = value
        .get("results")
        .and_then(|v| v.as_object())
        .ok_or_else(|| fail(3))?;
    let mut sections = Vec::new();
    for (key, kind, entity) in [
        ("tracks", Kind::Tracks, "track"),
        ("artists", Kind::Artists, "artist"),
        ("albums", Kind::Albums, "album"),
        ("playlists", Kind::Playlists, "playlist"),
    ] {
        let mut rows = Vec::new();
        if let Some(category) = results.get(key) {
            let hits = category
                .get("hits")
                .and_then(|v| v.as_array())
                .ok_or_else(|| fail(3))?;
            if hits.len() > ROWS {
                return Err(limit());
            }
            let mut seen = HashSet::new();
            for hit in hits {
                let raw = hit
                    .get("uri")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| fail(3))?;
                let uri = if entity == "playlist" {
                    playlist_uri(raw)?.ok_or_else(|| fail(9))?
                } else {
                    typed_id(raw, entity)?;
                    raw.to_owned()
                };
                if !seen.insert(uri.clone()) {
                    continue;
                }
                let name = hit
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| fail(3))?;
                let artist = hit
                    .get("artists")
                    .and_then(|v| v.as_array())
                    .and_then(|v| v.first())
                    .and_then(|v| v.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                rows.push(Entry {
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
