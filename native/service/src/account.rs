//! Compare opaque immutable profile identities without publishing them.
pub fn valid_native_username(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 256
        && value != "UNKNOWN"
        && !value.chars().any(char::is_control)
}

#[cfg(any(test, feature = "qualification"))]
#[path = "profile_qualification.rs"]
mod profile;
#[cfg(any(test, feature = "qualification"))]
pub use profile::*;
