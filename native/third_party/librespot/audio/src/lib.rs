#[macro_use]
extern crate log;

mod decrypt;
mod fetch;

pub mod body;
mod range_set;
pub mod scratch;

pub use decrypt::AudioDecrypt;
pub use fetch::{
    AudioFetchParams, AudioFile, AudioFileError, LoadCancellation, ResolvedAudioFile, StreamLoaderController,
    WeakLoadCancellation, cancellation_fixture_checks, parse_audio_range, parse_initial_range,
};
