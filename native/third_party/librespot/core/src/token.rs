// Ported from librespot-java. Relicensed under MIT with permission.

// Known scopes:
//   ugc-image-upload, playlist-read-collaborative, playlist-modify-private,
//   playlist-modify-public, playlist-read-private, user-read-playback-position,
//   user-read-recently-played, user-top-read, user-modify-playback-state,
//   user-read-currently-playing, user-read-playback-state, user-read-private, user-read-email,
//   user-library-modify, user-library-read, user-follow-modify, user-follow-read, streaming,
//   app-remote-control

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{sync::OnceCell, time::Instant};

use serde::Deserialize;
use thiserror::Error;

use crate::Error;

component! {
    TokenProvider : TokenProviderInner {
        tokens: Vec<Token> = vec![],
    }
}

#[derive(Debug, Error)]
pub enum TokenError {
    #[error("no tokens available")]
    Empty,
}

impl From<TokenError> for Error {
    fn from(err: TokenError) -> Self {
        Error::unavailable(err)
    }
}

#[derive(Clone, Debug)]
pub struct Token {
    pub access_token: String,
    pub expires_in: Duration,
    pub token_type: String,
    pub scopes: Vec<String>,
    // Retained for callers reporting the issue time. NTP can step this clock.
    pub timestamp: SystemTime,
    issued: Instant,
    boot_time: Option<Duration>,
}

// CLOCK_BOOTTIME counts Linux suspend time, which Instant can omit. Keep
// Instant as a fallback for older kernels and hosts without this clock.
#[cfg(target_os = "linux")]
fn boot_time() -> Option<Duration> {
    let mut value = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // SAFETY: the clock writes a timespec on success only.
    let time = unsafe {
        if libc::clock_gettime(libc::CLOCK_BOOTTIME, value.as_mut_ptr()) != 0 {
            return None;
        }
        value.assume_init()
    };
    Some(Duration::new(
        time.tv_sec.try_into().ok()?,
        time.tv_nsec.try_into().ok()?,
    ))
}

#[cfg(not(target_os = "linux"))]
fn boot_time() -> Option<Duration> {
    None
}

// One cell per refresh, shared only by callers of the same session and token type.
// Dropping the initializer lets another waiter take over without a detached task.
#[derive(Clone, Default)]
pub(crate) struct TokenCache(Arc<OnceCell<Result<Token, Arc<Error>>>>);

impl TokenCache {
    // Called under the component lock. Never hold it across a network await.
    pub(crate) fn current(&mut self) -> Self {
        if let Some(result) = self.0.get() {
            if !matches!(result, Ok(token) if !token.is_expired()) {
                *self = Self::default();
            }
        }
        self.clone()
    }

    pub(crate) async fn get_or_refresh<F: Future<Output = Result<Token, Error>>>(
        &self,
        session: &crate::Session,
        refresh: impl FnOnce() -> F,
    ) -> Result<&Token, Error> {
        if session.is_invalid() {
            return Err(crate::session::SessionError::NotConnected.into());
        }
        let result = match self.0.get() {
            Some(result) => result,
            None => tokio::select! {
                biased;
                _ = session.invalidated() => return Err(crate::session::SessionError::NotConnected.into()),
                // Only the initializer constructs the large HTTP future. Boxing
                // it here keeps it out of every caller and nested catalog request.
                result = self.0.get_or_init(|| async {
                    Box::pin(refresh()).await.map_err(Arc::new)
                }) => result,
            },
        };
        result.as_ref().map_err(|error| {
            // Keep typed HTTP statuses directly visible to playback diagnostics.
            if let Some(http) = error
                .error
                .downcast_ref::<crate::http_client::HttpClientError>()
            {
                return http.clone().into();
            }
            Error::new(error.kind, RefreshError(error.clone()))
        })
    }
}

#[derive(Debug)]
struct RefreshError(Arc<Error>);

impl std::fmt::Display for RefreshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token refresh failed")
    }
}

impl std::error::Error for RefreshError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.error.as_ref())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenData {
    access_token: String,
    expires_in: u64,
    token_type: String,
    scope: Vec<String>,
}

impl TokenProvider {
    fn find_token(&self, scopes: Vec<&str>) -> Option<usize> {
        self.lock(|inner| {
            (0..inner.tokens.len()).find(|&i| inner.tokens[i].in_scopes(scopes.clone()))
        })
    }

    // Not all combinations of scopes and client ID are allowed.
    // Depending on the client ID currently used, the function may return an error for specific scopes.
    // In this case get_token_with_client_id() can be used, where an appropriate client ID can be provided.
    // scopes must be comma-separated
    pub async fn get_token(&self, scopes: &str) -> Result<Token, Error> {
        let client_id = self.session().client_id();
        self.get_token_with_client_id(scopes, &client_id).await
    }

    pub async fn get_token_with_client_id(
        &self,
        scopes: &str,
        client_id: &str,
    ) -> Result<Token, Error> {
        if client_id.is_empty() {
            return Err(Error::invalid_argument("Client ID cannot be empty"));
        }

        if let Some(index) = self.find_token(scopes.split(',').collect()) {
            let cached_token = self.lock(|inner| inner.tokens[index].clone());
            if cached_token.is_expired() {
                self.lock(|inner| inner.tokens.remove(index));
            } else {
                return Ok(cached_token);
            }
        }

        trace!(
            "Requested token in scopes {scopes:?} unavailable or expired, requesting new token."
        );

        let query_uri = format!(
            "hm://keymaster/token/authenticated?scope={}&client_id={}&device_id={}",
            scopes,
            client_id,
            self.session().device_id(),
        );
        let request = self.session().mercury().get(query_uri)?;
        let response = request.await?;
        let data = response.payload.first().ok_or(TokenError::Empty)?.to_vec();
        let token = Token::from_json(String::from_utf8(data)?)?;
        self.lock(|inner| inner.tokens.push(token.clone()));
        Ok(token)
    }
}

impl Token {
    const EXPIRY_THRESHOLD: Duration = Duration::from_secs(10);

    pub fn new(
        access_token: String,
        expires_in: Duration,
        token_type: String,
        scopes: Vec<String>,
    ) -> Self {
        Self {
            access_token,
            expires_in,
            token_type,
            scopes,
            timestamp: SystemTime::now(),
            issued: Instant::now(),
            boot_time: boot_time(),
        }
    }

    pub fn from_json(body: String) -> Result<Self, Error> {
        let data: TokenData = serde_json::from_slice(body.as_ref())?;
        Ok(Self::new(
            data.access_token,
            Duration::from_secs(data.expires_in),
            data.token_type,
            data.scope,
        ))
    }

    pub fn is_expired(&self) -> bool {
        self.expired_at(boot_time())
    }

    fn expired_at(&self, boot_now: Option<Duration>) -> bool {
        let lifetime = self.expires_in.saturating_sub(Self::EXPIRY_THRESHOLD);
        // If a previously available clock regresses or fails, refresh once
        // instead of extending an uncertain grant through a possible suspend.
        self.issued.elapsed() >= lifetime
            || self.boot_time.is_some_and(|start| {
                boot_now
                    .and_then(|now| now.checked_sub(start))
                    .is_none_or(|age| age >= lifetime)
            })
    }

    pub fn in_scope(&self, scope: &str) -> bool {
        for s in &self.scopes {
            if *s == scope {
                return true;
            }
        }
        false
    }

    pub fn in_scopes(&self, scopes: Vec<&str>) -> bool {
        for s in scopes {
            if !self.in_scope(s) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn wall_clock_steps_do_not_extend_or_shorten_cache_lifetime() {
        let mut token = Token::new(
            String::new(),
            Duration::from_secs(60),
            String::new(),
            vec![],
        );
        token.timestamp = SystemTime::UNIX_EPOCH;
        assert!(!token.is_expired());
        token.timestamp = SystemTime::now() + Duration::from_secs(86400);
        tokio::time::advance(Duration::from_secs(50)).await;
        assert!(token.is_expired());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(start_paused = true)]
    async fn sleep_counts_even_if_runtime_time_stops() {
        let mut token = Token::new(
            String::new(),
            Duration::from_secs(60),
            String::new(),
            vec![],
        );
        assert!(token.boot_time.is_some());
        assert!(!token.is_expired());
        // Simulate suspend without moving the runtime clock or sleeping.
        token.boot_time = Some(Duration::from_secs(100));
        assert!(!token.expired_at(Some(Duration::from_secs(149))));
        assert!(token.expired_at(Some(Duration::from_secs(150))));
        assert!(token.expired_at(Some(Duration::from_secs(99))));
        assert!(token.expired_at(None));
        token.boot_time = None;
        assert!(!token.expired_at(None));
        tokio::time::advance(Duration::from_secs(50)).await;
        assert!(token.expired_at(None));
    }

    #[tokio::test]
    async fn expired_entry_is_replaced_once_for_the_next_callers() {
        let mut cache = TokenCache::default();
        let old = cache.current();
        let expired = Token::new(String::new(), Duration::ZERO, String::new(), Vec::new());
        assert!(old.0.set(Ok(expired)).is_ok());
        let next = cache.current();
        assert!(!Arc::ptr_eq(&old.0, &next.0));
        assert!(Arc::ptr_eq(&next.0, &cache.current().0));
    }
}
