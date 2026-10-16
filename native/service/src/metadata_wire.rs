//! One bounded diagnostic request; never selects a codec, key, or playback path.
use crate::{
    Failure, Result, generated::audio_files_extension::AudioFilesExtensionResponse, playback::TRACK,
};
use bytes::Bytes;
use http_body_util::{BodyExt, Limited};
use librespot_core::{session::Session, spotify_uri::SpotifyUri};
use librespot_protocol::{
    extended_metadata::{
        BatchedEntityRequest, BatchedExtensionResponse, EntityRequest, ExtensionQuery,
    },
    extension_kind::ExtensionKind,
    metadata::{AudioFile, Track},
};
use protobuf::{EnumOrUnknown, Message, MessageFull};
use rand::RngCore;
use serde::Serialize;
use serde_json::{Value, json};
use url::Url;

const MAX_BODY: usize = 64 * 1024;
const MAX_FILES: usize = 256;
// Fixed adapter-known codes; 10..13 are unknown to the frozen protobuf enum.
const FORMAT_CODES: [i32; 19] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 16, 18, 19, 20, 22,
];

fn fail(kind: i32) -> Failure {
    Failure::new("metadata_wire", kind)
}

#[derive(Default, Serialize)]
struct Files {
    raw_file_count: u32,
    known_format_count: u32,
    protocol_unknown_format_count: u32,
    unknown_format_count: u32,
    missing_format_count: u32,
    negative_format_count: u32,
    missing_file_id_count: u32,
    invalid_file_id_count: u32,
    missing_file_count: u32,
    format_histogram: [u32; 19],
}

impl Files {
    fn read<'a>(files: impl IntoIterator<Item = Option<&'a AudioFile>>) -> Result<Self> {
        let mut out = Self::default();
        for file in files {
            if out.raw_file_count as usize >= MAX_FILES {
                return Err(fail(8));
            }
            out.raw_file_count += 1;
            let Some(file) = file else {
                out.missing_file_count += 1;
                continue;
            };
            match &file.file_id {
                None => out.missing_file_id_count += 1,
                Some(id) if id.len() != 20 => out.invalid_file_id_count += 1,
                _ => (),
            }
            let Some(format) = &file.format else {
                out.missing_format_count += 1;
                continue;
            };
            let code = match format.enum_value() {
                Ok(value) => value as i32,
                Err(code) => {
                    out.protocol_unknown_format_count += 1;
                    code
                }
            };
            if let Some(index) = FORMAT_CODES.iter().position(|known| *known == code) {
                out.known_format_count += 1;
                out.format_histogram[index] += 1;
            } else {
                out.unknown_format_count += 1;
                if code < 0 {
                    out.negative_format_count += 1;
                }
            }
        }
        Ok(out)
    }
}

#[derive(Default)]
struct Extension {
    provider_header_present: bool,
    provider_status: i32,
    entity_header_present: bool,
    entity_status: i32,
    payload_parsed: bool,
    type_url_present: bool,
    type_url_matched: bool,
    files: Files,
}

#[derive(Default)]
pub struct Stats {
    request_attempted: bool,
    http_status: u16,
    response_matched: bool,
    batched_header_present: bool,
    track_identity_matched: bool,
    track: Extension,
    audio: Extension,
}
impl Stats {
    pub fn summary(&self, success: bool, native_username_stable: bool) -> Value {
        let mut out = json!({"event":"qualification_metadata_wire_summary", "success":success,
            "request_attempted":self.request_attempted,"http_status":self.http_status,
            "response_matched":self.response_matched,"batched_header_present":self.batched_header_present,
            "track_identity_matched":self.track_identity_matched,"native_username_stable":native_username_stable,
            "profile_qualification_skipped":true,"account_binding_qualified":false,
            "audio_key_accepted":false,"pcm_qualified":false,"hardware_actions":0});
        let object = out.as_object_mut().expect("fixed object");
        for (prefix, extension) in [("track", &self.track), ("audio", &self.audio)] {
            for (name, value) in [
                (
                    "provider_header_present",
                    json!(extension.provider_header_present),
                ),
                ("provider_status", json!(extension.provider_status)),
                (
                    "entity_header_present",
                    json!(extension.entity_header_present),
                ),
                ("entity_status", json!(extension.entity_status)),
                ("payload_parsed", json!(extension.payload_parsed)),
                ("type_url_present", json!(extension.type_url_present)),
                ("type_url_matched", json!(extension.type_url_matched)),
            ] {
                object.insert(format!("{prefix}_{name}"), value);
            }
            // Only fixed field names and bounded aggregate counts are serialized.
            let counts = serde_json::to_value(&extension.files).expect("fixed integer counts");
            for (name, value) in counts.as_object().expect("fixed object") {
                if prefix == "track" && name == "missing_file_count" {
                    continue;
                }
                object.insert(format!("{prefix}_{name}"), value.clone());
            }
        }
        out
    }
}

fn expected_gid() -> Result<[u8; 16]> {
    match SpotifyUri::from_uri(TRACK).map_err(|_| fail(3))? {
        SpotifyUri::Track { id } => Ok(id.to_raw()),
        _ => Err(fail(3)),
    }
}

fn type_url(
    any: &protobuf::well_known_types::any::Any,
    name: &str,
    extension: &mut Extension,
) -> Result<()> {
    extension.type_url_present = !any.type_url.is_empty();
    if extension.type_url_present {
        extension.type_url_matched = any.type_url == format!("type.googleapis.com/{name}");
        if !extension.type_url_matched {
            return Err(fail(3));
        }
    }
    Ok(())
}

fn track_payload(
    any: &protobuf::well_known_types::any::Any,
    extension: &mut Extension,
) -> Result<Track> {
    type_url(any, Track::descriptor().full_name(), extension)?;
    Track::parse_from_bytes(&any.value).map_err(|_| fail(3))
}

fn audio_payload(
    any: &protobuf::well_known_types::any::Any,
    extension: &mut Extension,
) -> Result<Files> {
    type_url(
        any,
        AudioFilesExtensionResponse::descriptor().full_name(),
        extension,
    )?;
    let response =
        AudioFilesExtensionResponse::parse_from_bytes(&any.value).map_err(|_| fail(3))?;
    Files::read(response.files.iter().map(|file| file.file.as_ref()))
}

fn parse(body: &[u8], stats: &mut Stats) -> Result<()> {
    if body.len() > MAX_BODY {
        return Err(fail(8));
    }
    let response = BatchedExtensionResponse::parse_from_bytes(body).map_err(|_| fail(3))?;
    stats.batched_header_present = response.header.is_some();
    if response.extended_metadata.len() != 2 {
        return Err(fail(3));
    }
    let mut track_seen = false;
    let mut audio_seen = false;
    for array in &response.extended_metadata {
        let extension = match array.extension_kind.enum_value() {
            Ok(ExtensionKind::TRACK_V4) if !track_seen => {
                track_seen = true;
                &mut stats.track
            }
            Ok(ExtensionKind::AUDIO_FILES) if !audio_seen => {
                audio_seen = true;
                &mut stats.audio
            }
            _ => return Err(fail(3)),
        };
        extension.provider_header_present = array.header.is_some();
        extension.provider_status = array
            .header
            .as_ref()
            .map_or(0, |header| header.provider_error_status);
        if array.extension_data.len() != 1 {
            return Err(fail(3));
        }
        let data = &array.extension_data[0];
        extension.entity_header_present = data.header.is_some();
        extension.entity_status = data.header.as_ref().map_or(0, |header| header.status_code);
        if data.entity_uri != TRACK {
            return Err(fail(9));
        }
        let any = data.extension_data.as_ref().ok_or_else(|| fail(3))?;
        match array.extension_kind.enum_value() {
            Ok(ExtensionKind::TRACK_V4) => {
                let track = track_payload(any, extension)?;
                if track.gid.as_deref() != Some(expected_gid()?.as_slice()) {
                    return Err(fail(9));
                }
                stats.track_identity_matched = true;
                extension.files = Files::read(track.file.iter().map(Some))?;
            }
            Ok(ExtensionKind::AUDIO_FILES) => {
                extension.files = audio_payload(any, extension)?;
            }
            _ => return Err(fail(3)),
        }
        extension.payload_parsed = true;
    }
    stats.response_matched = track_seen && audio_seen;
    Ok(())
}

fn endpoint(base: &str, country: &str, salt: u32) -> Result<Url> {
    let mut url = Url::parse(base).map_err(|_| fail(3))?;
    let host = url.host_str().ok_or_else(|| fail(3))?;
    if url.scheme() != "https"
        || !host.ends_with(".spotify.com")
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || country.len() > 2
        || !country.bytes().all(|byte| byte.is_ascii_uppercase())
    {
        return Err(fail(9));
    }
    url.set_path("/extended-metadata/v0/extended-metadata");
    url.query_pairs_mut()
        .append_pair("product", "0")
        .append_pair("country", country)
        .append_pair("salt", &salt.to_string());
    Ok(url)
}

fn request_body() -> Result<Vec<u8>> {
    BatchedEntityRequest {
        entity_request: vec![EntityRequest {
            entity_uri: TRACK.to_owned(),
            query: [ExtensionKind::TRACK_V4, ExtensionKind::AUDIO_FILES]
                .into_iter()
                .map(|kind| ExtensionQuery {
                    extension_kind: EnumOrUnknown::new(kind),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }],
        ..Default::default()
    }
    .write_to_bytes()
    .map_err(|_| fail(3))
}

pub async fn probe(session: &Session, stats: &mut Stats) -> Result<()> {
    // The caller bounds this entire operation, including resolver and token access, to ten seconds.
    let url = endpoint(
        &session
            .spclient()
            .base_url()
            .await
            .map_err(|error| Failure::core("metadata_wire", error))?,
        &session.country(),
        rand::rng().next_u32(),
    )?;
    let token = session
        .login5()
        .auth_token()
        .await
        .map_err(|error| Failure::core("metadata_wire", error))?;
    let client = session
        .spclient()
        .client_token()
        .await
        .map_err(|error| Failure::core("metadata_wire", error))?;
    let body = request_body()?;
    let request = hyper::Request::builder()
        .method("POST")
        .uri(url.as_str())
        .header("Content-Type", "application/x-protobuf")
        .header("Content-Length", body.len())
        .header(
            "Authorization",
            format!("{} {}", token.token_type, token.access_token),
        )
        .header("client-token", client)
        .body(Bytes::from(body))
        .map_err(|_| fail(3))?;
    let future = session
        .http_client()
        .request_fut(request)
        .map_err(|error| Failure::core("metadata_wire", error))?;
    stats.request_attempted = true;
    let response = future.await.map_err(|_| fail(14))?;
    stats.http_status = response.status().as_u16();
    if response.status() != hyper::StatusCode::OK {
        return Err(fail(7));
    }
    let body = Limited::new(response.into_body(), MAX_BODY)
        .collect()
        .await
        .map_err(|_| fail(8))?
        .to_bytes();
    parse(&body, stats)
}

pub fn fixture_checks() -> Result<u32> {
    use crate::generated::audio_files_extension::ExtendedAudioFile;
    use librespot_protocol::{
        entity_extension_data::{EntityExtensionData, EntityExtensionDataHeader},
        extended_metadata::{EntityExtensionDataArray, EntityExtensionDataArrayHeader},
    };
    use protobuf::{MessageField, well_known_types::any::Any};
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<()> {
        if !passed {
            return Err(Failure::new("fixture", 13));
        }
        checks += 1;
        Ok(())
    };
    let file = |code: Option<i32>| AudioFile {
        file_id: Some(vec![0x12; 20]),
        format: code.map(EnumOrUnknown::from_i32),
        ..Default::default()
    };
    let files: Vec<_> = [
        Some(0),
        Some(10),
        Some(11),
        Some(12),
        Some(13),
        Some(999),
        Some(-1),
        None,
    ]
    .into_iter()
    .map(file)
    .collect();
    let counts = Files::read(files.iter().map(Some))?;
    check(
        counts.raw_file_count == 8
            && counts.known_format_count == 5
            && counts.protocol_unknown_format_count == 6
            && counts.unknown_format_count == 2
            && counts.negative_format_count == 1
            && counts.missing_format_count == 1,
    )?;
    check(
        counts.format_histogram.iter().sum::<u32>() == counts.known_format_count
            && counts.format_histogram[10..14] == [1, 1, 1, 1],
    )?;
    check(Files::read(std::iter::repeat_n(Some(&files[0]), MAX_FILES)).is_ok())?;
    check(Files::read(std::iter::repeat_n(Some(&files[0]), MAX_FILES + 1)).is_err())?;
    let missing = Files::read([None])?;
    check(
        missing.missing_file_count == 1
            && missing.missing_file_id_count == 0
            && missing.missing_format_count == 0,
    )?;
    let invalid = AudioFile {
        file_id: Some(vec![0x12; 19]),
        ..Default::default()
    };
    check(Files::read([Some(&invalid)])?.invalid_file_id_count == 1)?;
    let track = Track {
        gid: Some(expected_gid()?.to_vec()),
        file: files,
        ..Default::default()
    };
    let audio = AudioFilesExtensionResponse {
        files: vec![
            ExtendedAudioFile {
                file: MessageField::some(file(Some(13))),
                ..Default::default()
            },
            ExtendedAudioFile::default(),
        ],
        ..Default::default()
    };
    let array = |kind: ExtensionKind, type_name: &str, value: Vec<u8>| EntityExtensionDataArray {
        extension_kind: EnumOrUnknown::new(kind),
        header: MessageField::some(EntityExtensionDataArrayHeader {
            provider_error_status: 0,
            ..Default::default()
        }),
        extension_data: vec![EntityExtensionData {
            entity_uri: TRACK.to_owned(),
            header: MessageField::some(EntityExtensionDataHeader {
                status_code: 200,
                ..Default::default()
            }),
            extension_data: MessageField::some(Any {
                type_url: format!("type.googleapis.com/{type_name}"),
                value,
                ..Default::default()
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    let response = BatchedExtensionResponse {
        extended_metadata: vec![
            array(
                ExtensionKind::TRACK_V4,
                Track::descriptor().full_name(),
                track.write_to_bytes().map_err(|_| fail(3))?,
            ),
            array(
                ExtensionKind::AUDIO_FILES,
                AudioFilesExtensionResponse::descriptor().full_name(),
                audio.write_to_bytes().map_err(|_| fail(3))?,
            ),
        ],
        ..Default::default()
    };
    let encode = |value: &BatchedExtensionResponse| value.write_to_bytes().map_err(|_| fail(3));
    let valid = |value: &BatchedExtensionResponse| -> Result<bool> {
        Ok(parse(&encode(value)?, &mut Stats::default()).is_ok())
    };
    let mut stats = Stats::default();
    parse(&encode(&response)?, &mut stats)?;
    check(
        stats.response_matched
            && stats.track_identity_matched
            && stats.track.payload_parsed
            && stats.audio.payload_parsed,
    )?;
    check(
        stats.track.files.raw_file_count == 8
            && stats.audio.files.raw_file_count == 2
            && stats.audio.files.missing_file_count == 1,
    )?;
    check(
        stats.track.provider_header_present
            && stats.track.entity_status == 200
            && !stats.batched_header_present,
    )?;
    check(
        stats.track.type_url_present
            && stats.track.type_url_matched
            && stats.audio.type_url_present
            && stats.audio.type_url_matched,
    )?;
    let mut omitted = response.clone();
    for extension in &mut omitted.extended_metadata {
        extension.header = MessageField::none();
        extension.extension_data[0].header = MessageField::none();
        extension.extension_data[0]
            .extension_data
            .as_mut()
            .ok_or_else(|| fail(3))?
            .type_url
            .clear();
    }
    let mut omitted_stats = Stats::default();
    parse(&encode(&omitted)?, &mut omitted_stats)?;
    check(
        omitted_stats.response_matched
            && !omitted_stats.track.type_url_present
            && !omitted_stats.track.type_url_matched
            && !omitted_stats.audio.type_url_present
            && !omitted_stats.audio.type_url_matched,
    )?;
    check(
        !omitted_stats.track.provider_header_present
            && !omitted_stats.track.entity_header_present
            && omitted_stats.track.provider_status == 0
            && omitted_stats.track.entity_status == 0,
    )?;
    let mut nonzero = response.clone();
    nonzero.extended_metadata[0]
        .header
        .as_mut()
        .ok_or_else(|| fail(3))?
        .provider_error_status = -7;
    nonzero.extended_metadata[1].extension_data[0]
        .header
        .as_mut()
        .ok_or_else(|| fail(3))?
        .status_code = 404;
    let mut nonzero_stats = Stats::default();
    parse(&encode(&nonzero)?, &mut nonzero_stats)?;
    check(nonzero_stats.track.provider_status == -7 && nonzero_stats.audio.entity_status == 404)?;
    let known: Vec<_> = FORMAT_CODES
        .into_iter()
        .map(|code| file(Some(code)))
        .collect();
    let known_counts = Files::read(known.iter().map(Some))?;
    check(
        known_counts.known_format_count == 19
            && known_counts.unknown_format_count == 0
            && known_counts.protocol_unknown_format_count == 4
            && known_counts.format_histogram == [1; 19],
    )?;
    check(
        counts.known_format_count + counts.unknown_format_count + counts.missing_format_count
            == counts.raw_file_count,
    )?;
    let audio_counts = &stats.audio.files;
    check(
        audio_counts.known_format_count
            + audio_counts.unknown_format_count
            + audio_counts.missing_format_count
            + audio_counts.missing_file_count
            == audio_counts.raw_file_count,
    )?;
    let no_id = AudioFile {
        format: Some(EnumOrUnknown::from_i32(0)),
        ..Default::default()
    };
    let mixed = Files::read([Some(&no_id), Some(&invalid), None])?;
    check(
        mixed.missing_file_id_count == 1
            && mixed.invalid_file_id_count == 1
            && mixed.missing_file_count == 1,
    )?;
    let mut reverse = response.clone();
    reverse.extended_metadata.reverse();
    check(valid(&reverse)?)?;
    let mut changed = response.clone();
    changed.extended_metadata.pop();
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[1] = changed.extended_metadata[0].clone();
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[1].extension_kind = EnumOrUnknown::new(ExtensionKind::ARTIST_V4);
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    let other = changed.extended_metadata[1].extension_data[0].clone();
    changed.extended_metadata[0].extension_data.push(other);
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_data[0].entity_uri =
        "spotify:track:SECRET-MARKER".to_owned();
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_data[0].extension_data = MessageField::none();
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(3))?
        .type_url = "type.googleapis.com/SECRET-MARKER".to_owned();
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(3))?
        .value = vec![0xff];
    check(!valid(&changed)?)?;
    let mut wrong_track = track.clone();
    wrong_track.gid = Some(vec![0x99; 16]);
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(3))?
        .value = wrong_track.write_to_bytes().map_err(|_| fail(3))?;
    check(!valid(&changed)?)?;
    let mut wrong_track = track.clone();
    wrong_track.gid = Some(vec![0x12; 15]);
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(3))?
        .value = wrong_track.write_to_bytes().map_err(|_| fail(3))?;
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[1].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(3))?
        .value = vec![0xff];
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[1].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(3))?
        .type_url = format!(
        "https://evil.invalid/{}",
        AudioFilesExtensionResponse::descriptor().full_name()
    );
    check(!valid(&changed)?)?;
    let mut large_track = track.clone();
    large_track.file = vec![file(Some(0)); MAX_FILES + 1];
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(3))?
        .value = large_track.write_to_bytes().map_err(|_| fail(3))?;
    check(!valid(&changed)?)?;
    let large_audio = AudioFilesExtensionResponse {
        files: vec![ExtendedAudioFile::default(); MAX_FILES + 1],
        ..Default::default()
    };
    let mut changed = response.clone();
    changed.extended_metadata[1].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(|| fail(3))?
        .value = large_audio.write_to_bytes().map_err(|_| fail(3))?;
    check(!valid(&changed)?)?;
    check(parse(&[0xff], &mut Stats::default()).is_err())?;
    check(parse(&vec![0; MAX_BODY + 1], &mut Stats::default()).is_err())?;
    for base in [
        "http://ap.spotify.com",
        "https://ap.spotify.com:444",
        "https://spotify.com",
        "https://ap.spotify.com.evil.invalid",
        "https://u@ap.spotify.com",
        "https://ap.spotify.com/path",
        "https://ap.spotify.com?x=1",
        "https://ap.spotify.com#x",
    ] {
        check(endpoint(base, "US", 1).is_err())?;
    }
    let url = endpoint("https://ap.spotify.com:443", "US", 1)?;
    check(
        url.path() == "/extended-metadata/v0/extended-metadata"
            && url.query() == Some("product=0&country=US&salt=1"),
    )?;
    let request = BatchedEntityRequest::parse_from_bytes(&request_body()?).map_err(|_| fail(3))?;
    check(
        request.header.is_none()
            && request.entity_request.len() == 1
            && request.entity_request[0].entity_uri == TRACK
            && request.entity_request[0].query.len() == 2
            && request.entity_request[0].query[0]
                .extension_kind
                .enum_value()
                == Ok(ExtensionKind::TRACK_V4)
            && request.entity_request[0].query[1]
                .extension_kind
                .enum_value()
                == Ok(ExtensionKind::AUDIO_FILES),
    )?;
    let summary = stats.summary(true, true).to_string();
    check(
        !summary.contains("SECRET-MARKER")
            && !summary.contains(TRACK)
            && !summary.contains("file_id\":")
            && !summary.contains("type.googleapis"),
    )?;
    Ok(checks)
}
