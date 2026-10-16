use std::{fmt::Debug, path::PathBuf};

use crate::{
    Metadata,
    artist::ArtistsWithRole,
    availability::{AudioItemAvailability, Availabilities, UnavailabilityReason},
    episode::Episode,
    error::MetadataError,
    image::{ImageSize, Images},
    restriction::Restrictions,
    track::{Track, Tracks},
};

use super::file::AudioFiles;

use librespot_core::{Error, Session, SpotifyUri, date::Date, session::UserData};

pub type AudioItemResult = Result<AudioItem, Error>;

#[derive(Debug, Clone)]
pub struct CoverImage {
    pub url: String,
    pub size: ImageSize,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone)]
pub struct AudioItem {
    pub track_id: SpotifyUri,
    pub uri: String,
    pub files: AudioFiles,
    pub name: String,
    pub covers: Vec<CoverImage>,
    pub language: Vec<String>,
    pub duration_ms: u32,
    pub is_explicit: bool,
    pub availability: AudioItemAvailability,
    pub alternatives: Option<Tracks>,
    pub unique_fields: UniqueFields,
}

#[derive(Debug, Clone)]
pub enum UniqueFields {
    Track {
        artists: ArtistsWithRole,
        album: String,
        album_artists: Vec<String>,
        popularity: u8,
        number: u32,
        disc_number: u32,
    },
    Local {
        // artists / album_artists can't be a Vec here, they are retrieved from metadata as a String,
        // and we cannot make any assumptions about them being e.g. comma-separated
        artists: Option<String>,
        album: Option<String>,
        album_artists: Option<String>,
        number: Option<u32>,
        disc_number: Option<u32>,
        path: PathBuf,
    },
    Episode {
        description: String,
        publish_time: Date,
        show_name: String,
    },
}

impl AudioItem {
    pub async fn get_file(session: &Session, uri: SpotifyUri) -> AudioItemResult {
        let image_url = session
            .get_user_attribute("image-url")
            .unwrap_or_else(|| String::from("https://i.scdn.co/image/{file_id}"));

        match uri {
            SpotifyUri::Track { .. } => {
                let mut track = Track::get(session, &uri).await?;
                if track.id != uri {
                    return Err(Error::failed_precondition("track_identity_mismatch"));
                }

                if track.duration <= 0 {
                    return Err(Error::unavailable(MetadataError::InvalidDuration(
                        track.duration,
                    )));
                }

                if track.is_explicit && session.filter_explicit_content() {
                    return Err(Error::unavailable(MetadataError::ExplicitContentFiltered));
                }

                let availability = if Date::now_utc() < track.earliest_live_timestamp {
                    Err(UnavailabilityReason::Embargo)
                } else {
                    available_for_user(
                        &session.user_data(),
                        &track.availability,
                        &track.restrictions,
                    )
                };
                // Identity, duration, explicit filtering, embargo, country, and catalogue gates
                // precede the one modern asset query. Existing files and alternatives are preserved.
                if needs_modern_files(&track, &availability) {
                    let files = session.spclient().get_audio_files(&uri).await?;
                    track.files = AudioFiles::from_checked_extension(&files)?;
                }

                let uri_string = uri.to_uri()?;
                let album = track.album.name;

                let album_artists = track
                    .album
                    .artists
                    .0
                    .into_iter()
                    .map(|a| a.name)
                    .collect::<Vec<String>>();

                let covers = get_covers(track.album.covers, image_url);

                let alternatives = if track.alternatives.is_empty() {
                    None
                } else {
                    Some(track.alternatives)
                };

                let popularity = track.popularity.clamp(0, 100) as u8;
                let number = track.number.max(0) as u32;
                let disc_number = track.disc_number.max(0) as u32;

                let unique_fields = UniqueFields::Track {
                    artists: track.artists_with_role,
                    album,
                    album_artists,
                    popularity,
                    number,
                    disc_number,
                };

                Ok(Self {
                    track_id: uri,
                    uri: uri_string,
                    files: track.files,
                    name: track.name,
                    covers,
                    language: track.language_of_performance,
                    duration_ms: track.duration as u32,
                    is_explicit: track.is_explicit,
                    availability,
                    alternatives,
                    unique_fields,
                })
            }
            SpotifyUri::Episode { .. } => {
                let episode = Episode::get(session, &uri).await?;

                if episode.duration <= 0 {
                    return Err(Error::unavailable(MetadataError::InvalidDuration(
                        episode.duration,
                    )));
                }

                if episode.is_explicit && session.filter_explicit_content() {
                    return Err(Error::unavailable(MetadataError::ExplicitContentFiltered));
                }

                let uri_string = uri.to_uri()?;

                let covers = get_covers(episode.covers, image_url);

                let availability = available_for_user(
                    &session.user_data(),
                    &episode.availability,
                    &episode.restrictions,
                );

                let unique_fields = UniqueFields::Episode {
                    description: episode.description,
                    publish_time: episode.publish_time,
                    show_name: episode.show_name,
                };

                Ok(Self {
                    track_id: uri,
                    uri: uri_string,
                    files: episode.audio,
                    name: episode.name,
                    covers,
                    language: vec![episode.language],
                    duration_ms: episode.duration as u32,
                    is_explicit: episode.is_explicit,
                    availability,
                    alternatives: None,
                    unique_fields,
                })
            }
            _ => Err(Error::unavailable(MetadataError::NonPlayable)),
        }
    }
}

fn needs_modern_files(track: &Track, availability: &AudioItemAvailability) -> bool {
    track.files.is_empty() && availability.is_ok()
}

/// Pure qualification checks for identity, restriction gating, and empty-file alternatives.
pub fn audio_files_fixture_checks() -> Result<u32, Error> {
    use super::file::AudioFileFormat;
    use librespot_core::{FileId, SpotifyId};
    use librespot_protocol::metadata::{
        Album as AlbumMessage, AudioFile, Date as DateMessage, Track as TrackMessage,
    };
    use protobuf::{EnumOrUnknown, MessageField};
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<(), Error> {
        if !passed {
            return Err(Error::internal("audio_files_fixture_failed"));
        }
        checks += 1;
        Ok(())
    };
    let uri = SpotifyUri::from_uri("spotify:track:4cOdK2wGLETKBW3PvgPWqT")?;
    let other = SpotifyUri::from_uri("spotify:track:0123456789ABCDEFGHIJKL")?;
    let message = TrackMessage {
        gid: Some(SpotifyId::try_from(&uri)?.to_raw().to_vec()),
        duration: Some(1000),
        album: MessageField::some(AlbumMessage {
            gid: Some(vec![0x12; 16]),
            date: MessageField::some(DateMessage {
                year: Some(2000),
                ..Default::default()
            }),
            ..Default::default()
        }),
        alternative: vec![TrackMessage {
            gid: Some(SpotifyId::try_from(&other)?.to_raw().to_vec()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut track = Track::try_from(&message)?;
    check(track.id == uri && track.id != other)?;
    for length in [0, 15, 17] {
        let mut wrong = message.clone();
        wrong.gid = Some(vec![0x12; length]);
        check(Track::try_from(&wrong).is_err())?;
    }
    check(needs_modern_files(&track, &Ok(())))?;
    for reason in [
        UnavailabilityReason::Embargo,
        UnavailabilityReason::Blacklisted,
        UnavailabilityReason::NotWhitelisted,
    ] {
        check(!needs_modern_files(&track, &Err(reason)))?;
    }
    let alternatives = track.alternatives.clone();
    track.files = AudioFiles::from_checked_extension(&[])?;
    check(track.files.is_empty() && track.alternatives.0 == alternatives.0)?;
    let file = AudioFile {
        file_id: Some(vec![0x12; 20]),
        format: Some(EnumOrUnknown::new(
            librespot_protocol::metadata::audio_file::Format::OGG_VORBIS_160,
        )),
        ..Default::default()
    };
    track.files = AudioFiles::from_checked_extension(&[file.clone()])?;
    check(
        !needs_modern_files(&track, &Ok(()))
            && track.files.get(&AudioFileFormat::OGG_VORBIS_160) == Some(&FileId([0x12; 20])),
    )?;
    check(AudioFiles::from_checked_extension(&[file.clone(), file.clone()])?.len() == 1)?;
    let mut bad = file.clone();
    bad.file_id = Some(vec![0x13; 20]);
    check(AudioFiles::from_checked_extension(&[file.clone(), bad]).is_err())?;
    for length in [0, 19, 21] {
        let mut bad = file.clone();
        bad.file_id = Some(vec![0x12; length]);
        check(AudioFiles::from_checked_extension(&[bad]).is_err())?;
    }
    let mut bad = file.clone();
    bad.format = None;
    check(AudioFiles::from_checked_extension(&[bad]).is_err())?;
    let mut bad = file.clone();
    bad.format = Some(EnumOrUnknown::from_i32(10));
    check(AudioFiles::from_checked_extension(&[bad]).is_err())?;
    check(AudioFiles::from_checked_extension(&vec![file; 257]).is_err())?;
    Ok(checks)
}

fn get_covers(covers: Images, image_url: String) -> Vec<CoverImage> {
    let mut covers = covers;

    covers.sort_by_key(|cover| std::cmp::Reverse(cover.width));

    covers
        .iter()
        .filter_map(|cover| {
            let cover_id = cover.id.to_string();

            if !cover_id.is_empty() {
                let cover_image = CoverImage {
                    url: image_url.replace("{file_id}", &cover_id),
                    size: cover.size,
                    width: cover.width,
                    height: cover.height,
                };

                Some(cover_image)
            } else {
                None
            }
        })
        .collect()
}

fn allowed_for_user(user_data: &UserData, restrictions: &Restrictions) -> AudioItemAvailability {
    let country = &user_data.country;
    let user_catalogue = match user_data.attributes.get("catalogue") {
        Some(catalogue) => catalogue,
        None => "premium",
    };

    for premium_restriction in restrictions.iter().filter(|restriction| {
        restriction
            .catalogue_strs
            .iter()
            .any(|restricted_catalogue| restricted_catalogue == user_catalogue)
    }) {
        if let Some(allowed_countries) = &premium_restriction.countries_allowed {
            // A restriction will specify either a whitelast *or* a blacklist,
            // but not both. So restrict availability if there is a whitelist
            // and the country isn't on it.
            if allowed_countries.iter().any(|allowed| country == allowed) {
                return Ok(());
            } else {
                return Err(UnavailabilityReason::NotWhitelisted);
            }
        }

        if let Some(forbidden_countries) = &premium_restriction.countries_forbidden {
            if forbidden_countries
                .iter()
                .any(|forbidden| country == forbidden)
            {
                return Err(UnavailabilityReason::Blacklisted);
            } else {
                return Ok(());
            }
        }
    }

    Ok(()) // no restrictions in place
}

fn available(availability: &Availabilities) -> AudioItemAvailability {
    if availability.is_empty() {
        // not all items have availability specified
        return Ok(());
    }

    if !(availability
        .iter()
        .any(|availability| Date::now_utc() >= availability.start))
    {
        return Err(UnavailabilityReason::Embargo);
    }

    Ok(())
}

fn available_for_user(
    user_data: &UserData,
    availability: &Availabilities,
    restrictions: &Restrictions,
) -> AudioItemAvailability {
    available(availability)?;
    allowed_for_user(user_data, restrictions)?;
    Ok(())
}
