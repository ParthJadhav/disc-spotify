//! Strict AUDIO_FILES response validation. No raw metadata or identifiers are logged.
use crate::protocol::{
    audio_files_extension::AudioFilesExtensionResponse,
    extended_metadata::BatchedExtensionResponse, extension_kind::ExtensionKind,
    metadata::AudioFile,
};
use crate::{Error, SpotifyUri};
use protobuf::{Message, MessageFull};
use std::collections::HashMap;

pub(super) const MAX_BODY: usize = 64 * 1024;
const MAX_FILES: usize = 256;

fn malformed() -> Error {
    Error::failed_precondition("audio_files_contract")
}

pub(super) fn endpoint(base: &str, country: &str, salt: u32) -> Result<url::Url, Error> {
    let mut url = url::Url::parse(base).map_err(|_| malformed())?;
    if url.scheme() != "https"
        || !url
            .host_str()
            .is_some_and(|host| host.ends_with(".spotify.com"))
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(malformed());
    }
    url.set_path("/extended-metadata/v0/extended-metadata");
    url.query_pairs_mut()
        .append_pair("product", "0")
        .append_pair("country", country)
        .append_pair("salt", &salt.to_string());
    Ok(url)
}

pub(super) fn validate_response(body: &[u8], uri: &SpotifyUri) -> Result<Vec<AudioFile>, Error> {
    if body.len() > MAX_BODY {
        return Err(Error::resource_exhausted("audio_files_body_limit"));
    }
    if !matches!(uri, SpotifyUri::Track { .. }) {
        return Err(malformed());
    }
    let response = BatchedExtensionResponse::parse_from_bytes(body).map_err(|_| malformed())?;
    if response.extended_metadata.len() != 1 {
        return Err(malformed());
    }
    let array = &response.extended_metadata[0];
    if array.extension_kind.enum_value() != Ok(ExtensionKind::AUDIO_FILES)
        || array
            .header
            .as_ref()
            .map(|header| header.provider_error_status)
            != Some(200)
        || array.extension_data.len() != 1
    {
        return Err(malformed());
    }
    let entity = &array.extension_data[0];
    if entity.header.as_ref().map(|header| header.status_code) != Some(200)
        || entity.entity_uri != uri.to_uri()?
    {
        return Err(malformed());
    }
    let any = entity.extension_data.as_ref().ok_or_else(malformed)?;
    if !any.type_url.is_empty()
        && any.type_url
            != format!(
                "type.googleapis.com/{}",
                AudioFilesExtensionResponse::descriptor().full_name()
            )
    {
        return Err(malformed());
    }
    let audio =
        AudioFilesExtensionResponse::parse_from_bytes(&any.value).map_err(|_| malformed())?;
    if audio.files.len() > MAX_FILES {
        return Err(Error::resource_exhausted("audio_files_count_limit"));
    }
    let mut formats = HashMap::<i32, Vec<u8>>::new();
    let mut ids = HashMap::<Vec<u8>, i32>::new();
    let mut files = Vec::new();
    for mut extended in audio.files {
        let file = extended.file.take().ok_or_else(malformed)?;
        let id = file.file_id.as_ref().ok_or_else(malformed)?;
        if id.len() != 20 || id.iter().all(|byte| *byte == 0) {
            return Err(malformed());
        }
        let format = file
            .format
            .as_ref()
            .ok_or_else(malformed)?
            .enum_value()
            .map_err(|_| malformed())? as i32;
        if formats.get(&format).is_some_and(|old| old != id)
            || ids.get(id).is_some_and(|old| *old != format)
        {
            return Err(malformed());
        }
        // Exact repeated (format, ID) pairs collapse to their first occurrence; conflicts refuse.
        if formats.contains_key(&format) {
            continue;
        }
        formats.insert(format, id.clone());
        ids.insert(id.clone(), format);
        files.push(file);
    }
    Ok(files)
}

/// Offline contract checks share the production parser and never create a session or request.
pub fn fixture_checks() -> Result<u32, Error> {
    use crate::protocol::{
        audio_files_extension::ExtendedAudioFile,
        entity_extension_data::{EntityExtensionData, EntityExtensionDataHeader},
        extended_metadata::{EntityExtensionDataArray, EntityExtensionDataArrayHeader},
        metadata::audio_file::Format,
    };
    use protobuf::{EnumOrUnknown, MessageField, well_known_types::any::Any};
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<(), Error> {
        if !passed {
            return Err(Error::internal("audio_files_fixture_failed"));
        }
        checks += 1;
        Ok(())
    };
    let uri = SpotifyUri::from_uri("spotify:track:4cOdK2wGLETKBW3PvgPWqT")?;
    let file = |format, byte| ExtendedAudioFile {
        file: MessageField::some(AudioFile {
            file_id: Some(vec![byte; 20]),
            format: Some(EnumOrUnknown::new(format)),
            ..Default::default()
        }),
        ..Default::default()
    };
    let audio = AudioFilesExtensionResponse {
        files: vec![
            file(Format::OGG_VORBIS_160, 0x12),
            file(Format::FLAC_FLAC, 0x13),
        ],
        ..Default::default()
    };
    let response = BatchedExtensionResponse {
        extended_metadata: vec![EntityExtensionDataArray {
            header: MessageField::some(EntityExtensionDataArrayHeader {
                provider_error_status: 200,
                ..Default::default()
            }),
            extension_kind: EnumOrUnknown::new(ExtensionKind::AUDIO_FILES),
            extension_data: vec![EntityExtensionData {
                header: MessageField::some(EntityExtensionDataHeader {
                    status_code: 200,
                    ..Default::default()
                }),
                entity_uri: uri.to_uri()?,
                extension_data: MessageField::some(Any {
                    type_url: format!(
                        "type.googleapis.com/{}",
                        AudioFilesExtensionResponse::descriptor().full_name()
                    ),
                    value: audio.write_to_bytes()?,
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    let bytes = |response: &BatchedExtensionResponse| response.write_to_bytes();
    let valid = |response: &BatchedExtensionResponse| -> Result<bool, Error> {
        Ok(validate_response(&bytes(response)?, &uri).is_ok())
    };
    let with_audio =
        |audio: &AudioFilesExtensionResponse| -> Result<BatchedExtensionResponse, Error> {
            let mut out = response.clone();
            out.extended_metadata[0].extension_data[0]
                .extension_data
                .as_mut()
                .ok_or_else(malformed)?
                .value = audio.write_to_bytes()?;
            Ok(out)
        };
    check(validate_response(&bytes(&response)?, &uri)?.len() == 2)?;
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(malformed)?
        .type_url
        .clear();
    check(valid(&changed)?)?;
    let mut reordered = audio.clone();
    reordered.files.reverse();
    check(
        validate_response(&bytes(&with_audio(&reordered)?)?, &uri)?[0].format
            == Some(EnumOrUnknown::new(Format::FLAC_FLAC)),
    )?;
    let mut duplicated = audio.clone();
    duplicated.files.push(duplicated.files[0].clone());
    check(validate_response(&bytes(&with_audio(&duplicated)?)?, &uri)?.len() == 2)?;
    let mut conflict = audio.clone();
    conflict.files.push(file(Format::OGG_VORBIS_160, 0x14));
    check(!valid(&with_audio(&conflict)?)?)?;
    let mut conflict = audio.clone();
    conflict.files.push(file(Format::OGG_VORBIS_96, 0x12));
    check(!valid(&with_audio(&conflict)?)?)?;
    check(
        validate_response(
            &bytes(&with_audio(&AudioFilesExtensionResponse::default())?)?,
            &uri,
        )?
        .is_empty(),
    )?;
    let mut limit = audio.clone();
    limit.files = vec![file(Format::OGG_VORBIS_160, 0x12); MAX_FILES];
    check(valid(&with_audio(&limit)?)?)?;
    limit.files.push(file(Format::OGG_VORBIS_160, 0x12));
    check(!valid(&with_audio(&limit)?)?)?;
    for length in [0, 19, 21] {
        let mut changed = audio.clone();
        changed.files[0]
            .file
            .as_mut()
            .ok_or_else(malformed)?
            .file_id = Some(vec![0x12; length]);
        check(!valid(&with_audio(&changed)?)?)?;
    }
    let mut changed = audio.clone();
    changed.files[0]
        .file
        .as_mut()
        .ok_or_else(malformed)?
        .file_id = Some(vec![0; 20]);
    check(!valid(&with_audio(&changed)?)?)?;
    let mut changed = audio.clone();
    changed.files[0]
        .file
        .as_mut()
        .ok_or_else(malformed)?
        .file_id = None;
    check(!valid(&with_audio(&changed)?)?)?;
    let mut changed = audio.clone();
    changed.files[0].file.as_mut().ok_or_else(malformed)?.format = None;
    check(!valid(&with_audio(&changed)?)?)?;
    let mut changed = audio.clone();
    changed.files[0].file.as_mut().ok_or_else(malformed)?.format =
        Some(EnumOrUnknown::from_i32(10));
    check(!valid(&with_audio(&changed)?)?)?;
    let mut changed = audio.clone();
    changed.files[0].file = MessageField::none();
    check(!valid(&with_audio(&changed)?)?)?;
    for denied in [0, 403, 404] {
        let mut changed = response.clone();
        changed.extended_metadata[0]
            .header
            .as_mut()
            .ok_or_else(malformed)?
            .provider_error_status = denied;
        check(!valid(&changed)?)?;
        let mut changed = response.clone();
        changed.extended_metadata[0].extension_data[0]
            .header
            .as_mut()
            .ok_or_else(malformed)?
            .status_code = denied;
        check(!valid(&changed)?)?;
    }
    let mut changed = response.clone();
    changed.extended_metadata[0].header = MessageField::none();
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_data[0].header = MessageField::none();
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed
        .extended_metadata
        .push(changed.extended_metadata[0].clone());
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_kind = EnumOrUnknown::new(ExtensionKind::TRACK_V4);
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    let other = changed.extended_metadata[0].extension_data[0].clone();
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
        .ok_or_else(malformed)?
        .type_url = "type.googleapis.com/SECRET-MARKER".to_owned();
    check(!valid(&changed)?)?;
    let mut changed = response.clone();
    changed.extended_metadata[0].extension_data[0]
        .extension_data
        .as_mut()
        .ok_or_else(malformed)?
        .value = vec![0xff];
    check(!valid(&changed)?)?;
    check(validate_response(&[0xff], &uri).is_err())?;
    check(validate_response(&vec![0; MAX_BODY + 1], &uri).is_err())?;
    let other = SpotifyUri::from_uri("spotify:track:0123456789ABCDEFGHIJKL")?;
    check(validate_response(&bytes(&response)?, &other).is_err())?;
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
    check(url.query() == Some("product=0&country=US&salt=1"))?;
    Ok(checks)
}
