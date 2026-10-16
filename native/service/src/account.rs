//! Compare opaque immutable profile identities without publishing them.
use crate::{Failure, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Limited};
use librespot_core::{http_client::HttpClient, session::Session};
use serde::Deserialize;
use zeroize::Zeroizing;

const MAX_PROFILE: usize = 8192;

#[derive(Default)]
pub struct Flags {
    pub grant_profile_accepted: bool,
    pub native_profile_accepted: bool,
    pub grant_native_account_agreement: bool,
    pub native_username_stable: bool,
}

pub fn valid_native_username(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 256
        && value != "UNKNOWN"
        && !value.chars().any(char::is_control)
}

#[derive(Deserialize)]
struct Profile {
    account_id: Zeroizing<String>,
}

fn parse(body: &[u8], phase: &'static str) -> Result<Zeroizing<String>> {
    if body.len() > MAX_PROFILE {
        return Err(Failure::new(phase, 8));
    }
    let profile: Profile = serde_json::from_slice(body).map_err(|_| Failure::new(phase, 3))?;
    if profile.account_id.trim().is_empty()
        || profile.account_id.len() > 128
        || profile.account_id.as_str() == "UNKNOWN"
        || profile.account_id.chars().any(char::is_control)
    {
        return Err(Failure::new(phase, 3));
    }
    Ok(profile.account_id)
}

pub async fn bearer_profile(
    http: &HttpClient,
    bearer: &str,
    phase: &'static str,
) -> Result<Zeroizing<String>> {
    let request = hyper::Request::builder()
        .method("GET")
        .uri("https://api.spotify.com/v1/me")
        .header("Authorization", format!("Bearer {bearer}"))
        .header("Accept", "application/json")
        .body(Bytes::new())
        .map_err(|_| Failure::new(phase, 3))?;
    let response = http
        .request_fut(request)
        .map_err(|error| Failure::core(phase, error))?
        .await
        .map_err(|_| Failure::new(phase, 14))?;
    if response.status() != hyper::StatusCode::OK {
        return Err(Failure::new(phase, 7));
    }
    let body = Limited::new(response.into_body(), MAX_PROFILE)
        .collect()
        .await
        .map_err(|_| Failure::new(phase, 8))?
        .to_bytes();
    let owned = Zeroizing::new(body.to_vec());
    parse(&owned, phase)
}

pub async fn native_profile(session: &Session) -> Result<Zeroizing<String>> {
    let phase = "native_profile";
    let token = session
        .token_provider()
        .get_token("user-read-private")
        .await
        .map_err(|error| Failure::core(phase, error))?;
    if token.token_type != "Bearer"
        || token.is_expired()
        || !token
            .scopes
            .iter()
            .any(|value| value == "user-read-private")
    {
        return Err(Failure::new(phase, 7));
    }
    bearer_profile(session.http_client(), &token.access_token, phase).await
}

pub fn fixture_checks() -> Result<u32> {
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<()> {
        if !passed {
            return Err(Failure::new("fixture", 13));
        }
        checks += 1;
        Ok(())
    };
    check(
        parse(
            br#"{"account_id":"immutable-A","id":"different"}"#,
            "fixture",
        )?
        .as_str()
            == "immutable-A",
    )?;
    for value in [
        br#"{"id":"legacy"}"#.as_slice(),
        br#"{"account_id":null}"#,
        br#"{"account_id":"UNKNOWN"}"#,
        br#"{"account_id":" "}"#,
        br#"{"account_id":"a\n"}"#,
        br#"{"account_id":"a","account_id":"b"}"#,
        b"[]",
    ] {
        check(parse(value, "fixture").is_err())?;
    }
    check(parse(&vec![b' '; MAX_PROFILE + 1], "fixture").is_err())?;
    check(valid_native_username("synthetic-canonical-user"))?;
    for invalid in ["", " ", "UNKNOWN", "synthetic\nuser", &"x".repeat(257)] {
        check(!valid_native_username(invalid))?;
    }
    Ok(checks)
}
