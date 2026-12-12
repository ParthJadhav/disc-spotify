// Discovery helpers share the library browser's validation, deadlines and view stack.
// Search is Spotify's own GraphQL "searchDesktop" (pathfinder), sent with the session's Login5 and client tokens;
// the older spclient searchview answers 400. It keeps only the first 20 hits per category (80 entries maximum).
const PATHFINDER: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
// searchDesktop persisted-query hashes from the open.spotify.com bundle, newest first. Spotify rotates them every
// few months; an unknown one answers 400/404/412 or PersistedQueryNotFound and the next is tried.
pub(super) const SEARCH_HASHES: [&str; 4] = [
    "eef7cc54888d91bdd6802623477873caa3948ae173a0c34fd86827b267e94c03",
    "fcad5a3e0d5af727fb76966f06971c19cfa2275e6ff7671196753e008611873c",
    "3c9d3f60dac5dea3876b6db3f534192b1c1d90032c4233c1bbaba526db41eb31",
    "4801118d4a100f756e833d33984436a3899cff359c532f8fd3aaf174b60b3b49",
];
// Contract provider-body ceiling, including unused search presentation fields.
const SEARCH_BODY: usize = 512 * 1024;
// Artist discographies have a separate bounded envelope; retained entities stay capped at 256.
const ARTIST_BODY: usize = 256 * 1024;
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
// Unknown fields (images, related entities and presentation data) are skipped
// by serde without constructing a Value tree. Malformed individual hits remain
// skippable, just like the original selective Value projection.
#[derive(Default)]
struct SearchMaybe<T>(Option<T>);
trait SearchShape { const KIND:u8; }
impl SearchShape for String { const KIND:u8=3; }
impl<T> SearchShape for Vec<T> { const KIND:u8=2; }
fn search_hits<'de,D:serde::Deserializer<'de>,T:serde::Deserialize<'de>>(d:D)->std::result::Result<Vec<T>,D::Error> {
    struct Visitor<T>(std::marker::PhantomData<T>);
    impl<'de,T:serde::Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
        type Value=Vec<T>;
        fn expecting(&self,f:&mut std::fmt::Formatter)->std::fmt::Result {f.write_str("at most 20 search hits")}
        fn visit_seq<A:serde::de::SeqAccess<'de>>(self,mut seq:A)->std::result::Result<Self::Value,A::Error> {
            // Ignore untrusted size_hint: tiny objects can expand far beyond the body cap.
            let mut items=Vec::with_capacity(ROWS);
            while items.len()<ROWS {
                let Some(item)=seq.next_element()? else {return Ok(items);};
                items.push(item);
            }
            if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(serde::de::Error::custom("search item limit"));
            }
            Ok(items)
        }
    }
    d.deserialize_seq(Visitor(std::marker::PhantomData))
}
#[derive(Default)]
struct SearchArray<T>(Vec<T>);
impl<T> SearchShape for SearchArray<T> {const KIND:u8=2;}
impl<'de,T:serde::Deserialize<'de>> serde::Deserialize<'de> for SearchArray<T> {
    fn deserialize<D:serde::Deserializer<'de>>(d:D)->std::result::Result<Self,D::Error> {
        search_hits(d).map(Self)
    }
}
impl<'de,T:serde::Deserialize<'de>+SearchShape> serde::Deserialize<'de> for SearchMaybe<T> {
    fn deserialize<D:serde::Deserializer<'de>>(d:D)->std::result::Result<Self,D::Error> {
        struct Visitor<T>(std::marker::PhantomData<T>);
        impl<'de,T:serde::Deserialize<'de>+SearchShape> serde::de::Visitor<'de> for Visitor<T> {
            type Value=SearchMaybe<T>;
            fn expecting(&self,f:&mut std::fmt::Formatter)->std::fmt::Result {f.write_str("optional search field")}
            fn visit_map<A:serde::de::MapAccess<'de>>(self,mut map:A)->std::result::Result<Self::Value,A::Error> {
                if T::KIND==1 {return T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(|v|SearchMaybe(Some(v)));}
                while map.next_entry::<serde::de::IgnoredAny,serde::de::IgnoredAny>()?.is_some(){}
                Ok(SearchMaybe(None))
            }
            fn visit_seq<A:serde::de::SeqAccess<'de>>(self,mut seq:A)->std::result::Result<Self::Value,A::Error> {
                if T::KIND==2 {return T::deserialize(serde::de::value::SeqAccessDeserializer::new(seq)).map(|v|SearchMaybe(Some(v)));}
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some(){}
                Ok(SearchMaybe(None))
            }
            fn visit_str<E:serde::de::Error>(self,v:&str)->std::result::Result<Self::Value,E> {
                if T::KIND==3 {T::deserialize(serde::de::value::StrDeserializer::new(v)).map(|v|SearchMaybe(Some(v)))}else{Ok(SearchMaybe(None))}
            }
            fn visit_bool<E:serde::de::Error>(self,_:bool)->std::result::Result<Self::Value,E>{Ok(SearchMaybe(None))}
            fn visit_i64<E:serde::de::Error>(self,_:i64)->std::result::Result<Self::Value,E>{Ok(SearchMaybe(None))}
            fn visit_u64<E:serde::de::Error>(self,_:u64)->std::result::Result<Self::Value,E>{Ok(SearchMaybe(None))}
            fn visit_f64<E:serde::de::Error>(self,_:f64)->std::result::Result<Self::Value,E>{Ok(SearchMaybe(None))}
            fn visit_unit<E:serde::de::Error>(self)->std::result::Result<Self::Value,E>{Ok(SearchMaybe(None))}
        }
        d.deserialize_any(Visitor(std::marker::PhantomData))
    }
}
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchName { name: SearchMaybe<String> }
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchArtist { profile: SearchMaybe<SearchName> }
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchArtists { items: SearchMaybe<SearchArray<SearchMaybe<SearchArtist>>> }
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchOwner { data: SearchMaybe<SearchName> }
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchData {
    #[serde(rename="__typename")] typename: SearchMaybe<String>,
    uri: SearchMaybe<String>, name: SearchMaybe<String>, profile: SearchMaybe<SearchName>,
    artists: SearchMaybe<SearchArtists>, #[serde(rename="ownerV2")] owner: SearchMaybe<SearchOwner>,
}
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchInner { data: SearchMaybe<SearchData> }
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchHit { data: SearchMaybe<SearchData>, item: SearchMaybe<SearchInner> }
#[derive(serde::Deserialize)]
struct SearchCategory { #[serde(deserialize_with="search_hits")] items: Vec<SearchMaybe<SearchHit>> }
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchResults {
    #[serde(rename="tracksV2")] tracks: Option<SearchCategory>,
    artists: Option<SearchCategory>,
    #[serde(rename="albumsV2")] albums: Option<SearchCategory>,
    playlists: Option<SearchCategory>,
}
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchEnvelope { #[serde(rename="searchV2")] results: Option<SearchResults> }
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchError { message: SearchMaybe<String> }
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SearchReply { data: SearchMaybe<SearchEnvelope>, errors: SearchMaybe<SearchArray<SearchMaybe<SearchError>>> }
impl SearchShape for SearchName { const KIND:u8=1; }
impl SearchShape for SearchArtist { const KIND:u8=1; }
impl SearchShape for SearchArtists { const KIND:u8=1; }
impl SearchShape for SearchOwner { const KIND:u8=1; }
impl SearchShape for SearchData { const KIND:u8=1; }
impl SearchShape for SearchInner { const KIND:u8=1; }
impl SearchShape for SearchHit { const KIND:u8=1; }
impl SearchShape for SearchEnvelope { const KIND:u8=1; }
impl SearchShape for SearchError { const KIND:u8=1; }
impl SearchReply {
    fn missing(&self)->bool {
        self.errors.0.as_ref().is_some_and(|errors|errors.0.iter().any(|e|
            e.0.as_ref().and_then(|e|e.message.0.as_ref()).is_some_and(|m|m.contains("PersistedQueryNotFound"))))
    }
}
#[cfg(test)]
fn persisted_query_missing(body:&[u8])->bool {
    serde_json::from_slice::<SearchReply>(body).is_ok_and(|r|r.missing())
}
// Opt-in (DISC_PLAYBACK_DIAGNOSTIC=1): which hash slot answered and how. Never the query, names, URIs or tokens.
fn search_diagnostic(slot: usize, status: u16, bytes: usize, outcome: &str) {
    if std::env::var_os("DISC_PLAYBACK_DIAGNOSTIC").as_deref() != Some(std::ffi::OsStr::new("1")) { return; }
    librespot_core::disc_eprintln!("{}", serde_json::json!({"event":"disc_search_v1","slot":slot,"status":status,"bytes":bytes,"outcome":outcome}));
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
    let response = session.http_client().request_once_with_cooldown(request)
        .await.map_err(|e| Failure::core(PHASE, e))?;
    *status = response.status().as_u16();
    if response.status() != hyper::StatusCode::OK {
        return Err(fail(7));
    }
    crate::response_body::read(response.into_body(), SEARCH_BODY)
        .await.map_err(|_| fail(8))
}
// Try the last successful hash first, then the remaining ones newest first.
// Each slot gets at most one attempt within the original search deadline.
async fn pathfinder_search(
    session: &Session,
    username: &str,
    query: &str,
    budget: &mut Budget,
    preferred: &mut usize,
) -> Result<Vec<Section>> {
    session_matches(session, username)?;
    budget.charge()?;
    let mut last = fail(7);
    let first = *preferred;
    for slot in std::iter::once(first).chain((0..SEARCH_HASHES.len()).filter(|&n| n != first)) {
        let mut status = 0;
        let body = search_body(query, SEARCH_HASHES[slot])?;
        let result = tokio::time::timeout(Duration::from_secs(10), pathfinder_post(session, body, &mut status))
            .await
            .map_err(|_| fail(4))?;
        session_matches(session, username)?;
        match result {
            Ok(bytes) => {
                let reply:SearchReply=serde_json::from_slice(&bytes).map_err(|_|fail(3))?;
                if reply.missing() {
                    search_diagnostic(slot,status,bytes.len(),"unknown_hash");
                    last=fail(7);
                } else {
                    let sections = search_reply_sections(reply)?;
                    *preferred = slot;
                    search_diagnostic(slot,status,bytes.len(),"ok");
                    return Ok(sections);
                }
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
        // An explicit hash refusal invalidates the preference even if a
        // subsequent fallback times out or the user cancels the search.
        *preferred = 0;
    }
    Err(last)
}
// data.searchV2.{tracksV2,artists,albumsV2,playlists}.items[]: a track sits one level deeper (items[].item.data).
// Restricted, unavailable or malformed hits are skipped, never the whole search.
#[cfg(test)]
fn search_sections(body: &[u8]) -> Result<Vec<Section>> {
    if body.len()>SEARCH_BODY {return Err(limit());}
    search_reply_sections(serde_json::from_slice(body).map_err(|_|fail(3))?)
}
fn search_reply_sections(reply: SearchReply) -> Result<Vec<Section>> {
    let results=reply.data.0.and_then(|d|d.results).ok_or_else(||fail(3))?;
    let mut sections=Vec::with_capacity(4);
    for (category,kind,entity) in [
        (results.tracks,Kind::Tracks,"track"), (results.artists,Kind::Artists,"artist"),
        (results.albums,Kind::Albums,"album"), (results.playlists,Kind::Playlists,"playlist"),
    ] {
        let mut rows=Vec::with_capacity(ROWS);
        if let Some(category)=category {
            let mut seen=HashSet::new();
            for hit in category.items {
                let Some(hit)=hit.0 else {continue;};
                let data=if entity=="track" {hit.item.0.and_then(|v|v.data.0)} else {hit.data.0};
                let Some(data)=data else {continue;};
                if matches!(data.typename.0.as_deref(),Some("NotFound"|"RestrictedContent")){continue;}
                let Some(raw)=data.uri.0 else {continue;};
                let uri=if entity=="playlist" {match playlist_uri(&raw){Ok(Some(uri))=>uri,_=>continue}}
                    else {if typed_id(&raw,entity).is_err(){continue;} raw};
                let name=if entity=="artist" {data.profile.0.and_then(|p|p.name.0)} else {data.name.0};
                let Some(name)=name else {continue;};
                if !seen.insert(uri.clone()){continue;}
                let artist=match entity {
                    "artist"=>None,
                    "playlist"=>data.owner.0.and_then(|o|o.data.0).and_then(|d|d.name.0),
                    _=>data.artists.0.and_then(|a|a.items.0).and_then(|a|a.0.into_iter().next()).and_then(|a|a.0)
                        .and_then(|a|a.profile.0).and_then(|p|p.name.0),
                }.unwrap_or_default();
                rows.push(Entry{owner:String::new(),uri,title:title(&name,entity),artist:text(&artist,96),art:Default::default(),duration_ms:None});
            }
        }
        sections.push((kind, Arc::new(rows)));
    }
    Ok(sections)
}
fn section_rows(sections: &[Section]) -> Vec<Entry> {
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
    let response: BatchedExtensionResponse = decode_bounded(body,ARTIST_BODY)?;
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
    let artist: Artist = decode_bounded(&any.value,ARTIST_BODY)?;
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
fn artist_sections(artist: &Artist, country: &str) -> Result<Vec<Section>> {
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
        for track in group.track.iter().take(ALBUM_TRACKS) {
            tracks.push(Entry::bare(metadata_uri(track.gid.as_deref(), "track")?));
        }
    }
    let mut albums = Vec::new();
    let mut seen = HashSet::new();
    'albums: for group in artist
        .album_group
        .iter()
        .chain(&artist.single_group)
        .chain(&artist.compilation_group)
    {
        for album in &group.album {
            if albums.len() == ALBUM_TRACKS {
                break 'albums;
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
    Ok(vec![(Kind::Tracks, Arc::new(tracks)), (Kind::Albums, Arc::new(albums))])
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
        frame.inline = Some(Arc::new(rows));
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
