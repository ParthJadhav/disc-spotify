use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use bytes::Bytes;
use futures_util::{FutureExt, future::IntoStream};
use governor::{
    Quota, RateLimiter, clock::MonotonicClock, middleware::NoOpMiddleware,
    state::keyed::DefaultKeyedStateStore,
};
use http::{Uri, header::HeaderValue};
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Request, Response, StatusCode, body::Incoming, header::USER_AGENT};
use hyper_proxy2::{Intercept, Proxy, ProxyConnector};
use hyper_util::{
    client::legacy::{Client, ResponseFuture, connect::HttpConnector},
    rt::TokioExecutor,
};
use nonzero_ext::nonzero;
use thiserror::Error;
use url::Url;

#[cfg(all(feature = "__rustls", not(feature = "native-tls")))]
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
#[cfg(all(feature = "native-tls", not(feature = "__rustls")))]
use hyper_tls::HttpsConnector;

use crate::{
    Error,
    config::{OS, os_version},
    date::Date,
    version::{FALLBACK_USER_AGENT, VERSION_STRING, spotify_version},
};

// The 30 seconds interval is documented by Spotify, but the calls per interval
// is a guesstimate and probably subject to licensing (purchasing extra calls)
// and may change at any time.
pub const RATE_LIMIT_INTERVAL: Duration = Duration::from_secs(30);
pub const RATE_LIMIT_MAX_WAIT: Duration = Duration::from_secs(10);
// Match the maximum provider floor enforced by saved-auth recovery.
const MAX_PROVIDER_WAIT: Duration = Duration::from_secs(30);
const MAX_COOLDOWNS: usize = 8;
pub const RATE_LIMIT_CALLS_PER_INTERVAL: u32 = 300;

// The audio reader rejects frames over 64 KiB. An unconstrained adaptive
// HTTP/1 read delivered 120 KiB at once on the DISC, even on loopback.
// Bound connection buffers without limiting the total streamed body length.
pub const HTTP1_MAX_BUFFER: usize = 64 * 1024;

// Spread callers after the minimum. Sample only the available space so
// that rounding down to a ceiling cannot bunch retries at that ceiling.
pub(crate) fn retry_delay(minimum: Duration, ceiling: Duration, rng: &mut impl rand::Rng) -> Duration {
    let room = ceiling.saturating_sub(minimum).as_millis().min(1000) as u32;
    if room == 0 {
        return minimum;
    }
    minimum + Duration::from_millis(rng.random_range(1..=room).into())
}

#[derive(Clone, Debug, Error)]
pub enum HttpClientError {
    #[error("Response body exceeds the client limit")]
    ResponseTooLarge,
    #[error("Response status code: {0}")]
    StatusCode(hyper::StatusCode),
    #[error("Response status code: 429")]
    RateLimited { retry_after: Duration },
}

impl From<HttpClientError> for Error {
    fn from(err: HttpClientError) -> Self {
        match err {
            HttpClientError::ResponseTooLarge => Error::data_loss(err),
            HttpClientError::RateLimited { .. } => Error::resource_exhausted(err),
            HttpClientError::StatusCode(code) => {
                // not exhaustive, but what reasonably could be expected
                match code {
                    StatusCode::GATEWAY_TIMEOUT | StatusCode::REQUEST_TIMEOUT => {
                        Error::deadline_exceeded(err)
                    }
                    StatusCode::GONE
                    | StatusCode::NOT_FOUND
                    | StatusCode::MOVED_PERMANENTLY
                    | StatusCode::PERMANENT_REDIRECT
                    | StatusCode::TEMPORARY_REDIRECT => Error::not_found(err),
                    StatusCode::FORBIDDEN | StatusCode::PAYMENT_REQUIRED => {
                        Error::permission_denied(err)
                    }
                    StatusCode::NETWORK_AUTHENTICATION_REQUIRED
                    | StatusCode::PROXY_AUTHENTICATION_REQUIRED
                    | StatusCode::UNAUTHORIZED => Error::unauthenticated(err),
                    StatusCode::EXPECTATION_FAILED
                    | StatusCode::PRECONDITION_FAILED
                    | StatusCode::PRECONDITION_REQUIRED => Error::failed_precondition(err),
                    StatusCode::RANGE_NOT_SATISFIABLE => Error::out_of_range(err),
                    StatusCode::INTERNAL_SERVER_ERROR
                    | StatusCode::MISDIRECTED_REQUEST
                    | StatusCode::SERVICE_UNAVAILABLE
                    | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => Error::unavailable(err),
                    StatusCode::BAD_REQUEST
                    | StatusCode::HTTP_VERSION_NOT_SUPPORTED
                    | StatusCode::LENGTH_REQUIRED
                    | StatusCode::METHOD_NOT_ALLOWED
                    | StatusCode::NOT_ACCEPTABLE
                    | StatusCode::PAYLOAD_TOO_LARGE
                    | StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE
                    | StatusCode::UNSUPPORTED_MEDIA_TYPE
                    | StatusCode::URI_TOO_LONG => Error::invalid_argument(err),
                    StatusCode::TOO_MANY_REQUESTS => Error::resource_exhausted(err),
                    StatusCode::NOT_IMPLEMENTED => Error::unimplemented(err),
                    _ => Error::unknown(err),
                }
            }
        }
    }
}

/// Classify connector evidence before the service erases the error chain.
/// Text matching is limited to resolver and certificate-time errors because
/// native-tls/platform resolvers do not expose portable typed variants.
pub fn diagnostic_reason(error:&(dyn std::error::Error+'static))->&'static str {
    let mut cause=Some(error);
    let mut reason="unknown";
    while let Some(error)=cause {
        if let Some(http)=error.downcast_ref::<hyper_util::client::legacy::Error>() {
            if http.is_connect(){reason="unreachable";}
        }
        if let Some(io)=error.downcast_ref::<std::io::Error>() {
            if matches!(io.kind(),std::io::ErrorKind::TimedOut|std::io::ErrorKind::ConnectionRefused
                |std::io::ErrorKind::ConnectionReset|std::io::ErrorKind::ConnectionAborted
                |std::io::ErrorKind::NotConnected|std::io::ErrorKind::UnexpectedEof|std::io::ErrorKind::BrokenPipe)
                || matches!(io.kind(),std::io::ErrorKind::NetworkUnreachable|std::io::ErrorKind::HostUnreachable) {reason="unreachable";}
        }
        let text=error.to_string().to_ascii_lowercase();
        if ["certificate has expired","certificate is not yet valid","certificate not yet valid","certificate verify failed: certificate has expired"].iter().any(|s|text.contains(s)){return "clock";}
        if ["dns error","failed to lookup address","name or service not known","temporary failure in name resolution","nodename nor servname provided"].iter().any(|s|text.contains(s)){return "dns";}
        cause=error.source();
    }
    reason
}

type HyperClient = Client<ProxyConnector<HttpsConnector<HttpConnector>>, Full<bytes::Bytes>>;


#[cfg(feature = "__offline-http-fixture")]
enum Backend {
    Network(OnceLock<HyperClient>),
    Scripted {
        client: Client<offline_http::MemoryConnector, Full<Bytes>>,
        state: std::sync::Arc<offline_http::State>,
    },
}

pub struct HttpClient {
    #[cfg(feature = "native-tls")]
    tls_connector: Option<native_tls::TlsConnector>,
    user_agent: HeaderValue,
    proxy_url: Option<Url>,
    #[cfg(not(feature = "__offline-http-fixture"))]
    hyper_client: OnceLock<HyperClient>,
    #[cfg(feature = "__offline-http-fixture")]
    backend: Backend,

    // Keep deadlines across cancelled request futures without retaining URLs,
    // headers, tokens or response bodies. Entries exist only after a 429.
    cooldowns: Mutex<Vec<(String, tokio::time::Instant)>>,
    rate_limiter:
        RateLimiter<String, DefaultKeyedStateStore<String>, MonotonicClock, NoOpMiddleware>,
}

#[cfg(all(feature="native-tls",not(feature="__rustls")))]
fn tcp_connector()->HttpConnector {
    let mut http=HttpConnector::new();
    http.enforce_http(false);
    http.set_connect_timeout(Some(Duration::from_secs(5)));
    http.set_keepalive(Some(Duration::from_secs(30)));
    http.set_keepalive_interval(Some(Duration::from_secs(5)));
    http.set_keepalive_retries(Some(3));
    http
}

impl HttpClient {
    pub fn new(proxy_url: Option<&Url>) -> Self {
        let zero_str = String::from("0");
        let os_version = os_version();

        let (spotify_platform, os_version) = match OS {
            "android" => ("Android", os_version),
            "ios" => ("iOS", os_version),
            "macos" => ("OSX", zero_str),
            "windows" => ("Win32", zero_str),
            _ => ("Linux", zero_str),
        };

        let user_agent_str = &format!(
            "Spotify/{} {}/{} ({})",
            spotify_version(),
            spotify_platform,
            os_version,
            VERSION_STRING
        );

        let user_agent = HeaderValue::from_str(user_agent_str).unwrap_or_else(|err| {
            error!("Invalid user agent <{user_agent_str}>: {err}");
            HeaderValue::from_static(FALLBACK_USER_AGENT)
        });

        let replenish_interval_ns =
            RATE_LIMIT_INTERVAL.as_nanos() / RATE_LIMIT_CALLS_PER_INTERVAL as u128;
        let quota = Quota::with_period(Duration::from_nanos(replenish_interval_ns as u64))
            .expect("replenish interval should be valid")
            .allow_burst(nonzero![RATE_LIMIT_CALLS_PER_INTERVAL]);
        let rate_limiter = RateLimiter::keyed(quota);

        Self {
            #[cfg(feature = "native-tls")]
            tls_connector: None,
            user_agent,
            proxy_url: proxy_url.cloned(),
            #[cfg(not(feature = "__offline-http-fixture"))]
            hyper_client: OnceLock::new(),
            #[cfg(feature = "__offline-http-fixture")]
            backend: Backend::Network(OnceLock::new()),
            cooldowns: Mutex::new(Vec::new()),
            rate_limiter,
        }
    }


    /// Build an exclusive synthetic, in-memory HTTP backend. Requires a
    /// current Tokio runtime; no production connector is initialized.
    #[cfg(feature = "__offline-http-fixture")]
    pub fn new_scripted(script: offline_http::Script) -> Self {
        let mut client = Self::new(None);
        let (scripted, state) = script.into_client();
        client.backend = Backend::Scripted { client: scripted, state };
        client
    }

    #[cfg(feature = "__offline-http-fixture")]
    pub(crate) fn is_scripted(&self) -> bool {
        matches!(&self.backend, Backend::Scripted { .. })
    }

    #[cfg(feature = "native-tls")]
    pub fn with_tls(proxy_url: Option<&Url>, connector: native_tls::TlsConnector) -> Self {
        let mut client = Self::new(proxy_url);
        client.tls_connector = Some(connector);
        client
    }

    fn try_create_hyper_client(&self, proxy_url: Option<&Url>) -> Result<HyperClient, Error> {
        // configuring TLS is expensive and should be done once per process

        #[cfg(all(feature = "__rustls", not(feature = "native-tls")))]
        let https_connector = {
            #[cfg(feature = "rustls-tls-native-roots")]
            let tls = HttpsConnectorBuilder::new().with_native_roots()?;
            #[cfg(feature = "rustls-tls-webpki-roots")]
            let tls = HttpsConnectorBuilder::new().with_webpki_roots();
            tls.https_or_http().enable_http1().enable_http2().build()
        };

        #[cfg(all(feature = "native-tls", not(feature = "__rustls")))]
        let https_connector = {
            let tls=match self.tls_connector.clone() {
                Some(tls)=>tls,
                None=>native_tls::TlsConnector::new().map_err(Error::unavailable)?,
            };
            HttpsConnector::from((tcp_connector(),tokio_native_tls::TlsConnector::from(tls)))
        };

        // When not using a proxy a dummy proxy is configured that will not intercept any traffic.
        // This prevents needing to carry the Client Connector generics through the whole project
        let proxy = match &proxy_url {
            Some(proxy_url) => Proxy::new(Intercept::All, proxy_url.to_string().parse()?),
            None => Proxy::new(Intercept::None, Uri::from_static("0.0.0.0")),
        };
        let proxy_connector = ProxyConnector::from_proxy(https_connector, proxy)?;

        let client = Client::builder(TokioExecutor::new())
            .http1_max_buf_size(HTTP1_MAX_BUFFER)
            .pool_idle_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(1)
            .http2_adaptive_window(true)
            .build(proxy_connector);
        Ok(client)
    }

    #[cfg(not(feature = "__offline-http-fixture"))]
    fn hyper_client(&self) -> &HyperClient {
        self.hyper_client
            .get_or_init(|| self.try_create_hyper_client(self.proxy_url.as_ref()).unwrap())
    }

    fn check_cooldown(&self, host: &str) -> Result<(), Error> {
        let mut entries = self.cooldowns.lock().unwrap_or_else(|e| e.into_inner());
        if entries.is_empty() {
            return Ok(());
        }
        let now = tokio::time::Instant::now();
        entries.retain(|(_, until)| *until > now);
        if let Some((_, until)) = entries.iter().find(|(name, _)| name.eq_ignore_ascii_case(host)) {
            return Err(HttpClientError::RateLimited { retry_after: *until - now }.into());
        }
        Ok(())
    }

    fn throttle(&self, host: &str, wait: Duration) -> Duration {
        let mut entries = self.cooldowns.lock().unwrap_or_else(|e| e.into_inner());
        let now = tokio::time::Instant::now();
        let until = now + wait;
        if let Some((_, prior)) = entries.iter_mut().find(|(name, _)| name.eq_ignore_ascii_case(host)) {
            // A late response from another request must not shorten this wait.
            *prior = (*prior).max(until);
            return *prior - now;
        }
        if entries.len() == MAX_COOLDOWNS {
            // Keep the longest outstanding waits when the table fills.
            if let Some((index, (_, earliest))) = entries.iter().enumerate().min_by_key(|(_, entry)| entry.1) {
                if *earliest >= until {
                    return wait;
                }
                entries.swap_remove(index);
            }
        }
        entries.push((host.to_owned(), until));
        wait
    }

    /// Record a 429 from a buffered or streaming request to this host.
    pub fn record_throttle(&self, host: &str, headers: &HeaderMap<HeaderValue>) -> Duration {
        let hint = Self::provider_wait(headers).unwrap_or_default();
        self.throttle(host, hint.max(Duration::from_secs(1)))
    }

    /// Return the original status without retrying. Use on dedicated hosts
    /// where a 429 should pause subsequent requests to the same host.
    pub async fn request_once_with_cooldown(&self, req: Request<Bytes>) -> Result<Response<Incoming>, Error> {
        let uri = req.uri().clone();
        let response = self.request_fut(req)?.await.map_err(Error::unavailable)?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            self.record_throttle(uri.host().unwrap_or_default(), response.headers());
        }
        Ok(response)
    }

    pub async fn request(&self, req: Request<Bytes>) -> Result<Response<Incoming>, Error> {
        debug!("Requesting {}", req.uri());
        let (parts, body) = req.into_parts();
        let host = parts.uri.host().unwrap_or_default();
        let mut retries = 0;
        loop {
            let mut req = Request::builder()
                .method(parts.method.clone())
                .uri(parts.uri.clone())
                .version(parts.version)
                .body(body.clone())?;
            *req.headers_mut() = parts.headers.clone();

            let response = self.request_fut(req)?.await?;
            let code = response.status();
            if code.is_success() {
                return Ok(response);
            }
            if code != StatusCode::TOO_MANY_REQUESTS {
                return Err(HttpClientError::StatusCode(code).into());
            }
            let wait = self.record_throttle(host, response.headers());
            drop(response);
            if retries >= 2 || wait > RATE_LIMIT_MAX_WAIT {
                return Err(HttpClientError::RateLimited { retry_after: wait }.into());
            }
            retries += 1;
            let delay = retry_delay(wait, RATE_LIMIT_MAX_WAIT, &mut rand::rng());
            tokio::time::sleep(delay).await;
        }
    }

    pub async fn request_body(&self, req: Request<Bytes>) -> Result<Bytes, Error> {
        self.read_body(req, 1024 * 1024).await
    }

    // AP discovery, client tokens and Login5 only need small control replies.
    pub(crate) async fn request_auth_body(&self, req: Request<Bytes>) -> Result<Bytes, Error> {
        self.read_body(req, 64 * 1024).await
    }

    async fn read_body(&self, req: Request<Bytes>, limit: usize) -> Result<Bytes, Error> {
        use hyper::body::Body;

        let mut body = self.request(req).await?.into_body();
        if body.size_hint().lower() > limit as u64 {
            return Err(HttpClientError::ResponseTooLarge.into());
        }
        // Accumulate data in one buffer. Retaining a Bytes per chunk can
        // consume much more memory than the payload for tiny HTTP chunks.
        let mut result = Vec::new();
        while let Some(frame) = body.frame().await {
            let Ok(data) = frame?.into_data() else { continue };
            if data.len() > limit - result.len() {
                return Err(HttpClientError::ResponseTooLarge.into());
            }
            if result.is_empty() && body.is_end_stream() {
                return Ok(data);
            }
            result.extend_from_slice(&data);
        }
        Ok(Bytes::from(result))
    }

    pub fn request_stream(&self, req: Request<Bytes>) -> Result<IntoStream<ResponseFuture>, Error> {
        Ok(self.request_fut(req)?.into_stream())
    }

    pub fn request_fut(&self, mut req: Request<Bytes>) -> Result<ResponseFuture, Error> {
        // Raw catalog and streaming requests share hosts with retrying calls.
        // Preserve raw response status, but respect an existing cooldown.
        self.check_cooldown(req.uri().host().unwrap_or_default())?;
        #[cfg(feature = "__offline-http-fixture")]
        if let Backend::Scripted { state, .. } = &self.backend {
            state.dispatch()?;
        }
        let headers_mut = req.headers_mut();
        headers_mut.insert(USER_AGENT, self.user_agent.clone());

        // For rate limiting we cannot *just* depend on Spotify sending us HTTP/429
        // Retry-After headers. For example, when there is a service interruption
        // and HTTP/500 is returned, we don't want to DoS the Spotify infrastructure.
        // Keep the final two labels, including the dot, in one allocation.
        let host = req.uri().host().unwrap_or_default();
        let start = host.rmatch_indices('.').nth(1).map_or(0, |(i, _)| i + 1);
        let domain = host[start..].to_ascii_lowercase();
        self.rate_limiter.check_key(&domain).map_err(|e| {
            Error::resource_exhausted(format!(
                "rate limited for at least another {} seconds",
                e.wait_time_from(Instant::now()).as_secs()
            ))
        })?;

        #[cfg(not(feature = "__offline-http-fixture"))]
        {
            Ok(self.hyper_client().request(req.map(Full::new)))
        }
        #[cfg(feature = "__offline-http-fixture")]
        {
            match &self.backend {
                Backend::Network(cell) => {
                    let client = cell.get_or_init(|| {
                        self.try_create_hyper_client(self.proxy_url.as_ref()).unwrap()
                    });
                    Ok(client.request(req.map(Full::new)))
                }
                Backend::Scripted { client, state } => {
                    state.dispatch()?;
                    Ok(client.request(req.map(Full::new)))
                }
            }
        }
    }

    // Audio range requests hold a streamer slot while waiting. Keep their
    // existing maximum separate from saved-auth recovery's longer floor.
    pub fn get_retry_after(headers: &HeaderMap<HeaderValue>) -> Option<Duration> {
        Self::provider_wait(headers).map(|wait| wait.min(RATE_LIMIT_MAX_WAIT))
    }

    fn provider_wait(headers: &HeaderMap<HeaderValue>) -> Option<Duration> {
        let now = Date::now_utc().as_timestamp_ms();
        let value = |name: &str| headers.get(name)?.to_str().ok().map(str::trim);
        let akamai = value("X-RateLimit-Next")
            .and_then(|v| Date::from_iso8601(v).ok())
            .map(|date| date.as_timestamp_ms().saturating_sub(now));
        let fastly = value("Fastly-RateLimit-Reset")
            .and_then(|v| v.parse::<i64>().ok())
            .map(|ms| ms.saturating_sub(now));
        let generic = value("Retry-After").and_then(|v| {
            if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
                // An oversized decimal duration still asks us to back off.
                return Some(v.parse::<i64>().unwrap_or(i64::MAX).saturating_mul(1000));
            }
            if v.parse::<i64>().is_ok_and(|v| v < 0) {
                return Some(0);
            }
            time::OffsetDateTime::parse(v, &time::format_description::well_known::Rfc2822)
                .ok()
                .map(|date| ((date.unix_timestamp_nanos() / 1_000_000) as i64).saturating_sub(now))
        });
        // An invalid or stale CDN header cannot mask a longer provider hint.
        [akamai, fastly, generic].into_iter().flatten().max()
            .map(|ms| Duration::from_millis(ms.max(0) as u64).min(MAX_PROVIDER_WAIT))
    }
}

#[cfg(all(feature = "__offline-http-fixture", not(debug_assertions)))]
compile_error!("__offline-http-fixture is forbidden without debug_assertions");

/// Synthetic HTTP only. Never use this feature in shipping artifacts.
#[cfg(feature = "__offline-http-fixture")]
pub mod offline_http {
    use std::{
        collections::{HashMap, HashSet, VecDeque},
        fmt, future::{Future, Ready, ready}, io, pin::Pin,
        sync::{Arc, Mutex, MutexGuard},
        task::{Context, Poll},
    };
    use bytes::Bytes;
    use http::{HeaderMap, Request, Response, StatusCode, Uri};
    use http_body_util::{BodyExt, Limited};
    use hyper::{body::{Body, Frame, Incoming, SizeHint}, rt::{Read, ReadBufCursor, Write}};
    use hyper_util::{
        client::legacy::{Client, connect::{Connected, Connection}},
        rt::TokioIo,
    };
    use tokio::{io::DuplexStream, sync::{mpsc, oneshot, watch}, task::JoinHandle};
    use tower_service::Service;

    /// A real Hyper parser failure over memory I/O, with no network connector.
    pub async fn malformed_response_error()->hyper::Error {
        use http_body_util::Full;
        use tokio::io::{AsyncReadExt,AsyncWriteExt};
        let (client,mut server)=tokio::io::duplex(4096);
        let (mut sender,connection)=hyper::client::conn::http1::handshake::<_,Full<Bytes>>(TokioIo::new(client)).await.unwrap();
        let connection=tokio::spawn(connection);
        let responder=tokio::spawn(async move {
            let mut request=[0u8;4096];let _=server.read(&mut request).await;
            server.write_all(b"HTTP/1.1 invalid-status\r\n\r\n").await.unwrap();
            server.shutdown().await.unwrap();
        });
        let error=sender.send_request(Request::builder().uri("/").body(Full::new(Bytes::new())).unwrap()).await.err().unwrap();
        drop(sender);let _=connection.await;responder.await.unwrap();error
    }

    // Full bounded library-filter scans need up to 115 scripted requests.
    const MAX_STEPS: usize = 256;
    const MAX_FRAMES: usize = 32;
    // Permit both realistic Search replies and a body just over its 512 KiB cap.
    const MAX_REPLY: usize = 1024 * 1024;
    const MAX_TOTAL_REPLY: usize = 2_097_152;
    const MAX_REQUEST: usize = 65_536;
    const MAX_HEADERS: usize = 16_384;
    const MAX_TARGET: usize = 4_096;
    const DUPLEX_CAPACITY: usize = 4_096;
    const EVENT_CAPACITY: usize = 4_096;
    const MAX_TASKS: usize = MAX_STEPS * 8;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum HoldPoint { Headers, Body(usize) }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ScriptError {
        Bounds, Origin, Reply, UnexpectedOrigin, UnexpectedRequest,
        UnexpectedConnection, Exhausted, Release, ReleaseDropped,
        EventChannel, DroppedControl, Unfinished, Server, AfterFinish,
    }
    impl fmt::Display for ScriptError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "offline_http:{self:?}")
        }
    }
    impl std::error::Error for ScriptError {}
    fn transport(error: ScriptError) -> io::Error { io::Error::other(error) }

    /// The checker sees an absolute URI, original headers and at most 65536
    /// request bytes. Check method, path/query, required headers and protobuf.
    /// Checkers must terminate and must not perform external I/O.
    pub struct Step {
        pub origin: Uri,
        pub check: fn(&Request<Bytes>) -> bool,
        pub reply: Reply,
    }

    /// Finite HTTP response. Headers/Body(i) holds are entered only when that
    /// stage is polled. Body indices refer to frames, not HTTP wire chunks.
    /// disconnect deliberately closes before response headers; body_error
    /// emits an I/O error after the supplied frames. They are mutually exclusive.
    /// expected_cancel requires an unreleased declared hold and a natural
    /// client-I/O drop at that hold. finish-driven teardown never satisfies it.
    pub struct Reply {
        pub status: StatusCode,
        pub headers: HeaderMap,
        pub frames: Vec<Bytes>,
        pub holds: Vec<HoldPoint>,
        pub disconnect: bool,
        pub body_error: bool,
        pub expected_cancel: Option<HoldPoint>,
    }
    impl Reply {
        pub fn response(status: StatusCode, frames: Vec<Bytes>) -> Self {
            Self { status, headers: HeaderMap::new(), frames, holds: Vec::new(),
                disconnect: false, body_error: false, expected_cancel: None }
        }
        pub fn ok(body: impl Into<Bytes>) -> Self {
            Self::response(StatusCode::OK, vec![body.into()])
        }
        pub fn disconnect() -> Self {
            Self { disconnect: true, ..Self::response(StatusCode::OK, Vec::new()) }
        }
        pub fn with_hold(mut self, point: HoldPoint) -> Self {
            self.holds.push(point); self
        }
        pub fn expect_cancel(mut self, point: HoldPoint) -> Self {
            if !self.holds.contains(&point) { self.holds.push(point); }
            self.expected_cancel = Some(point); self
        }
        pub fn with_body_error(mut self) -> Self { self.body_error = true; self }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Event {
        Connected { step: usize },
        Request { step: usize },
        Held { step: usize, point: HoldPoint },
        Released { step: usize, point: HoldPoint },
        BodyPolled { step: usize, frame: usize },
        ResponseComplete { step: usize },
        BodyError { step: usize },
        Disconnected { step: usize, expected: bool },
        Failure(ScriptError),
    }

    pub struct Script { state: Arc<State> }
    pub struct Control {
        state: Arc<State>,
        events: mpsc::Receiver<Event>,
        result: Option<Result<(), ScriptError>>,
    }
    struct Record {
        accepted: bool,
        completed: bool,
        disconnected: bool,
        canceled: bool,
        expected_cancel: Option<HoldPoint>,
        held: Option<HoldPoint>,
    }
    struct Inner {
        steps: VecDeque<(usize, Step)>,
        records: Vec<Record>,
        active: Option<usize>,
        releases: HashMap<(usize, HoldPoint), oneshot::Sender<()>>,
        tasks: Vec<JoinHandle<()>>,
        spawning: usize,
        failure: Option<ScriptError>,
        finishing: bool,
    }
    pub(super) struct State {
        inner: Mutex<Inner>,
        events: mpsc::Sender<Event>,
        shutdown: watch::Sender<bool>,
        spawn_changed: watch::Sender<()>,
    }

    fn origin_valid(uri: &Uri) -> bool {
        matches!(uri.scheme_str(), Some("http" | "https"))
            && uri.authority().is_some_and(|a| {
                a.as_str().len() <= 2048 && !a.as_str().contains('@')
                    && a.as_str().is_ascii()
            })
            && uri.path_and_query().is_none_or(|p| p.as_str() == "/")
    }
    fn same_origin(left: &Uri, right: &Uri) -> bool {
        left.scheme() == right.scheme() && left.authority() == right.authority()
    }
    fn headers_size(headers: &HeaderMap) -> usize {
        headers.iter().map(|(name, value)| name.as_str().len() + value.as_bytes().len()).sum()
    }

    impl Script {
        /// 1..=256 ordered steps; <=32 frames and <=1 MiB per reply;
        /// <=2 MiB aggregate replies, <=16 KiB headers per reply.
        /// Channels contain bounded metadata only. No file/env response loaders.
        pub fn new(steps: Vec<Step>) -> Result<(Self, Control), ScriptError> {
            if steps.is_empty() || steps.len() > MAX_STEPS { return Err(ScriptError::Bounds); }
            let mut total = 0usize;
            for step in &steps {
                if !origin_valid(&step.origin) { return Err(ScriptError::Origin); }
                let reply = &step.reply;
                let bytes = reply.frames.iter().try_fold(0usize, |n, b| n.checked_add(b.len()))
                    .ok_or(ScriptError::Bounds)?;
                total = total.checked_add(bytes).ok_or(ScriptError::Bounds)?;
                if reply.frames.len() > MAX_FRAMES || bytes > MAX_REPLY
                    || total > MAX_TOTAL_REPLY || headers_size(&reply.headers) > MAX_HEADERS {
                    return Err(ScriptError::Bounds);
                }
                let mut holds = HashSet::new();
                if reply.holds.iter().any(|point| {
                    !holds.insert(*point) || matches!(point, HoldPoint::Body(i) if *i >= reply.frames.len())
                }) || reply.expected_cancel.is_some_and(|point| !holds.contains(&point))
                    || (reply.disconnect && (reply.body_error || !reply.frames.is_empty()
                        || reply.holds.iter().any(|p| matches!(p, HoldPoint::Body(_)))))
                    // HTTP/1 framing is owned by Hyper. Conflicting custom
                    // lengths/transfer encodings would invalidate frame accounting.
                    || reply.headers.contains_key(http::header::CONTENT_LENGTH)
                    || reply.headers.contains_key(http::header::TRANSFER_ENCODING)
                    || reply.status.is_informational()
                    || reply.status == StatusCode::NO_CONTENT
                    || reply.status == StatusCode::NOT_MODIFIED {
                    return Err(ScriptError::Reply);
                }
            }
            let records = steps.iter().map(|s| Record {
                accepted: false, completed: false, disconnected: false,
                canceled: false,
                expected_cancel: s.reply.expected_cancel, held: None,
            }).collect();
            let (events, receiver) = mpsc::channel(EVENT_CAPACITY);
            let (shutdown, _) = watch::channel(false);
            let (spawn_changed, _) = watch::channel(());
            let state = Arc::new(State { inner: Mutex::new(Inner {
                steps: steps.into_iter().enumerate().collect(), records, active: None,
                releases: HashMap::new(), tasks: Vec::new(), spawning: 0, failure: None, finishing: false,
            }), events, shutdown, spawn_changed });
            Ok((Self { state: state.clone() }, Control { state, events: receiver, result: None }))
        }
        pub(super) fn into_client(self) -> (Client<MemoryConnector, http_body_util::Full<Bytes>>, Arc<State>) {
            let state = self.state;
            let client = Client::builder(FixtureExecutor(state.clone()))
                .pool_max_idle_per_host(0)
                .retry_canceled_requests(false)
                .build(MemoryConnector(state.clone()));
            (client, state)
        }
    }

    impl State {
        fn lock(&self) -> MutexGuard<'_, Inner> {
            self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
        }
        fn latch(&self, inner: &mut Inner, error: ScriptError) -> ScriptError {
            if inner.failure.is_none() {
                inner.failure = Some(error);
                let _ = self.events.try_send(Event::Failure(error));
            }
            inner.failure.unwrap()
        }
        fn emit(&self, inner: &mut Inner, event: Event) -> Result<(), ScriptError> {
            self.events.try_send(event).map_err(|_| self.latch(inner, ScriptError::EventChannel))
        }
        pub(super) fn dispatch(&self) -> Result<(), io::Error> {
            let mut inner = self.lock();
            if let Some(error) = inner.failure { return Err(transport(error)); }
            if inner.finishing {
                let error = self.latch(&mut inner, ScriptError::AfterFinish);
                return Err(transport(error));
            }
            Ok(())
        }
        fn admit(&self, origin: &Uri) -> Result<(usize, Step), io::Error> {
            self.dispatch()?;
            let mut inner = self.lock();
            if inner.finishing || inner.failure.is_some() {
                return Err(transport(inner.failure.unwrap_or(ScriptError::AfterFinish)));
            }
            if inner.active.is_some() {
                let error = self.latch(&mut inner, ScriptError::UnexpectedConnection);
                return Err(transport(error));
            }
            let Some((id, step)) = inner.steps.pop_front() else {
                let error = self.latch(&mut inner, ScriptError::Exhausted);
                return Err(transport(error));
            };
            if !same_origin(origin, &step.origin) {
                let error = self.latch(&mut inner, ScriptError::UnexpectedOrigin);
                return Err(transport(error));
            }
            inner.active = Some(id);
            self.emit(&mut inner, Event::Connected { step: id }).map_err(transport)?;
            Ok((id, step))
        }
        fn fail(&self, error: ScriptError) -> io::Error {
            transport(self.latch(&mut self.lock(), error))
        }
        fn accepted(&self, id: usize) -> Result<(), io::Error> {
            let mut inner = self.lock();
            if let Some(error) = inner.failure { return Err(transport(error)); }
            if inner.finishing || inner.records[id].accepted {
                let error = self.latch(&mut inner, ScriptError::UnexpectedRequest);
                return Err(transport(error));
            }
            inner.records[id].accepted = true;
            self.emit(&mut inner, Event::Request { step: id }).map_err(transport)
        }
        fn hold(&self, id: usize, point: HoldPoint) -> Result<oneshot::Receiver<()>, io::Error> {
            let mut inner = self.lock();
            if let Some(error) = inner.failure { return Err(transport(error)); }
            if inner.finishing || inner.records[id].held.is_some() {
                let error = self.latch(&mut inner, ScriptError::Release);
                return Err(transport(error));
            }
            let (sender, receiver) = oneshot::channel();
            inner.records[id].held = Some(point);
            inner.releases.insert((id, point), sender);
            self.emit(&mut inner, Event::Held { step: id, point }).map_err(transport)?;
            Ok(receiver)
        }
        fn complete(&self, id: usize, body_error: bool) -> Result<(), io::Error> {
            let mut inner = self.lock();
            if let Some(error) = inner.failure { return Err(transport(error)); }
            if !inner.records[id].completed {
                inner.records[id].completed = true;
                let event = if body_error { Event::BodyError { step: id } }
                    else { Event::ResponseComplete { step: id } };
                self.emit(&mut inner, event).map_err(transport)?;
            }
            Ok(())
        }
        fn disconnected(&self, id: usize) {
            let mut inner = self.lock();
            let record = &mut inner.records[id];
            if record.disconnected { return; }
            record.disconnected = true;
            // Only a client driver that drops before finish may certify an
            // expected cancellation. A released hold is never cancellation.
            let canceled = !inner.finishing && inner.records[id].accepted
                && inner.records[id].held.is_some()
                && inner.records[id].held == inner.records[id].expected_cancel;
            let expected = inner.records[id].completed || canceled;
            if canceled {
                inner.records[id].completed = true;
                inner.records[id].canceled = true;
                inner.records[id].held = None;
                // Keep the release sender alive until teardown; closing it
                // here could manufacture an unrelated ReleaseDropped fault.
            }
            if inner.active == Some(id) { inner.active = None; }
            if !expected { self.latch(&mut inner, ScriptError::Unfinished); }
            let _ = self.emit(&mut inner, Event::Disconnected { step: id, expected });
        }
        fn server_done(&self, id: usize, errored: bool) {
            let mut inner = self.lock();
            if inner.active == Some(id) { inner.active = None; }
            // An intentional fault or a completed/canceled response may cause
            // Hyper to report a connection error. Incomplete work never passes.
            if errored && !inner.records[id].completed && !inner.finishing {
                self.latch(&mut inner, ScriptError::Server);
            }
        }
        fn spawn<F>(&self, future: F)
        where F: Future<Output = ()> + Send + 'static {
            let runtime = match tokio::runtime::Handle::try_current() {
                Ok(runtime) => runtime,
                Err(_) => {
                    let _ = self.fail(ScriptError::Server);
                    drop(future);
                    return;
                }
            };
            let admitted = {
                let mut inner = self.lock();
                if inner.finishing || inner.failure.is_some() {
                    false
                } else if inner.tasks.len() + inner.spawning >= MAX_TASKS {
                    self.latch(&mut inner, ScriptError::Bounds);
                    false
                } else {
                    inner.spawning += 1;
                    true
                }
            };
            if !admitted {
                // A captured MemoryIo may lock State when this future drops.
                drop(future);
                return;
            }
            let mut reservation = SpawnReservation { state: self, active: true };
            // A shutdown runtime may destroy the submitted future inline.
            // Never hold State's mutex across spawn, abort, or future drop.
            let task = runtime.spawn(future);
            let abort = task.abort_handle();
            let stop = {
                let mut inner = self.lock();
                inner.tasks.push(task);
                inner.spawning -= 1;
                reservation.active = false;
                inner.finishing || inner.failure.is_some()
            };
            self.spawn_changed.send_replace(());
            if stop { abort.abort(); }
        }
    }


    // Ensure unwinding a synchronous spawn registration cannot leave finish
    // waiting on a reservation that will never acquire a retained handle.
    struct SpawnReservation<'a> { state: &'a State, active: bool }
    impl Drop for SpawnReservation<'_> {
        fn drop(&mut self) {
            if self.active {
                {
                    let mut inner = self.state.lock();
                    inner.spawning -= 1;
                    self.state.latch(&mut inner, ScriptError::Server);
                }
                self.state.spawn_changed.send_replace(());
            }
        }
    }

    impl Control {
        /// Metadata channel remains open until Control/HTTP owners are dropped.
        /// Use try_next_event to drain finite queued events after an operation.
        pub async fn next_event(&mut self) -> Option<Event> { self.events.recv().await }
        pub fn try_next_event(&mut self) -> Option<Event> { self.events.try_recv().ok() }

        /// Only the currently observed, unreleased hold may be released.
        /// Wrong step/point, duplicate release, or a dropped receiver latches failure.
        pub fn release(&mut self, step: usize, point: HoldPoint) -> Result<(), ScriptError> {
            let mut inner = self.state.lock();
            if let Some(error) = inner.failure { return Err(error); }
            if inner.finishing || inner.records.get(step).is_none_or(|r| r.held != Some(point)) {
                return Err(self.state.latch(&mut inner, ScriptError::Release));
            }
            let Some(sender) = inner.releases.remove(&(step, point)) else {
                return Err(self.state.latch(&mut inner, ScriptError::Release));
            };
            if sender.send(()).is_err() {
                return Err(self.state.latch(&mut inner, ScriptError::ReleaseDropped));
            }
            inner.records[step].held = None;
            self.state.emit(&mut inner, Event::Released { step, point })
        }

        /// Call after the Native operation and (for cancellation) its expected
        /// Disconnected event. This does not wait indefinitely for held work:
        /// it closes admission, snapshots accounting, signals shutdown, aborts
        /// every retained client/server task, and awaits every JoinHandle.
        /// No unfinished response can be made successful by this teardown.
        /// Poll finish to completion; dropping it aborts but cannot certify joins.
        pub async fn finish(&mut self) -> Result<(), ScriptError> {
            if let Some(result) = self.result { return result; }
            // Subscribe before closing admission so even an inline completion
            // between the counter check and changed() cannot lose its wake.
            let mut spawn_changed = self.state.spawn_changed.subscribe();
            let releases = {
                let mut inner = self.state.lock();
                inner.finishing = true;
                if !inner.steps.is_empty() || inner.records.iter().any(|r| !r.accepted || !r.completed
                    || (r.expected_cancel.is_some() && !r.canceled)) {
                    self.state.latch(&mut inner, ScriptError::Unfinished);
                }
                std::mem::take(&mut inner.releases)
            };
            // Channel destruction can wake a task; do it outside State's lock.
            drop(releases);
            self.state.shutdown.send_replace(true);
            loop {
                if self.state.lock().spawning == 0 { break; }
                // The private sender is retained by self.state throughout this
                // wait. Its closure is not an externally permitted operation.
                if spawn_changed.changed().await.is_err() {
                    self.state.latch(&mut self.state.lock(), ScriptError::Server);
                    break;
                }
            }
            let tasks = {
                let mut inner = self.state.lock();
                std::mem::take(&mut inner.tasks)
            };
            for task in &tasks { task.abort(); }
            // Keep ownership in Control across awaits: canceling finish must
            // not detach handles whose abortion has not yet been acknowledged.
            {
                let mut inner = self.state.lock();
                inner.tasks = tasks;
            }
            loop {
                let task = self.state.lock().tasks.pop();
                let Some(task) = task else { break; };
                // A canceled finish leaves this aborting task detached; its
                // AbortOnDrop guard prevents live orphaned work.
                let mut task = AbortOnDrop(Some(task));
                if let Some(handle) = task.0.as_mut() {
                    if handle.await.is_err_and(|error| error.is_panic()) {
                        self.state.latch(&mut self.state.lock(), ScriptError::Server);
                    }
                }
                drop(task.0.take());
            }
            let result = self.state.lock().failure.map_or(Ok(()), Err);
            self.result = Some(result);
            result
        }
    }
    impl Drop for Control {
        fn drop(&mut self) {
            if self.result.is_none() {
                let (tasks, releases) = {
                    let mut inner = self.state.lock();
                    self.state.latch(&mut inner, ScriptError::DroppedControl);
                    inner.finishing = true;
                    (std::mem::take(&mut inner.tasks), std::mem::take(&mut inner.releases))
                };
                self.state.shutdown.send_replace(true);
                drop(releases);
                // Registrations already reserved before finishing retain their
                // late handles and abort them outside the mutex as well.
                for task in tasks { task.abort(); }
            }
        }
    }
    struct AbortOnDrop(Option<JoinHandle<()>>);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            if let Some(task) = &self.0 { task.abort(); }
        }
    }

    #[derive(Clone)]
    struct FixtureExecutor(Arc<State>);
    impl<F> hyper::rt::Executor<F> for FixtureExecutor
    where F: Future + Send + 'static, F::Output: Send + 'static {
        fn execute(&self, future: F) {
            self.0.spawn(async move { let _ = future.await; });
        }
    }

    #[derive(Clone)]
    pub(super) struct MemoryConnector(Arc<State>);
    pub(super) struct MemoryIo {
        io: TokioIo<DuplexStream>,
        state: Arc<State>,
        step: usize,
    }
    impl Connection for MemoryIo {
        fn connected(&self) -> Connected { Connected::new() }
    }
    impl Read for MemoryIo {
        fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: ReadBufCursor<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.io).poll_read(cx, buf)
        }
    }
    impl Write for MemoryIo {
        fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.io).poll_write(cx, buf)
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.io).poll_flush(cx)
        }
        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.io).poll_shutdown(cx)
        }
        fn is_write_vectored(&self) -> bool { self.io.is_write_vectored() }
        fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
        }
    }
    impl Drop for MemoryIo {
        fn drop(&mut self) { self.state.disconnected(self.step); }
    }
    impl Service<Uri> for MemoryConnector {
        type Response = MemoryIo;
        type Error = io::Error;
        type Future = Ready<Result<MemoryIo, io::Error>>;
        fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
            Poll::Ready(self.0.dispatch())
        }
        fn call(&mut self, origin: Uri) -> Self::Future {
            let (id, step) = match self.0.admit(&origin) {
                Ok(admission) => admission, Err(error) => return ready(Err(error)),
            };
            let (client, server) = tokio::io::duplex(DUPLEX_CAPACITY);
            let state = self.0.clone();
            let owned = Arc::new(Mutex::new(Some(step)));
            let mut shutdown = state.shutdown.subscribe();
            let server_state = state.clone();
            state.spawn(async move {
                let service_state = server_state.clone();
                let service = hyper::service::service_fn(move |request| {
                    let step = owned.lock().unwrap_or_else(|p| p.into_inner()).take();
                    serve(service_state.clone(), id, step, request)
                });
                let mut builder = hyper::server::conn::http1::Builder::new();
                builder.keep_alive(false).max_buf_size(MAX_HEADERS);
                let connection = builder.serve_connection(TokioIo::new(server), service);
                let errored = tokio::select! {
                    biased;
                    _ = shutdown.changed() => false,
                    result = connection => result.is_err(),
                };
                server_state.server_done(id, errored);
            });
            ready(Ok(MemoryIo { io: TokioIo::new(client), state, step: id }))
        }
    }

    async fn serve(state: Arc<State>, id: usize, step: Option<Step>, request: Request<Incoming>)
        -> Result<Response<ScriptBody>, io::Error> {
        let step = step.ok_or_else(|| state.fail(ScriptError::UnexpectedRequest))?;
        state.dispatch()?;
        let authority = step.origin.authority().unwrap().as_str();
        let target = request.uri().path_and_query().map_or("/", |p| p.as_str());
        if request.uri().scheme().is_some() || request.uri().authority().is_some()
            || !target.starts_with('/') || target.starts_with("//") || target.len() > MAX_TARGET
            || headers_size(request.headers()) > MAX_HEADERS
            || request.headers().get_all(http::header::HOST).iter().count() != 1
            || request.headers().get(http::header::HOST).and_then(|v| v.to_str().ok()) != Some(authority) {
            return Err(state.fail(ScriptError::UnexpectedRequest));
        }
        let absolute: Uri = format!("{}://{}{}", step.origin.scheme_str().unwrap(), authority, target)
            .parse().map_err(|_| state.fail(ScriptError::UnexpectedRequest))?;
        let (mut parts, body) = request.into_parts();
        parts.uri = absolute;
        let body = Limited::new(body, MAX_REQUEST).collect().await
            .map_err(|_| state.fail(ScriptError::UnexpectedRequest))?.to_bytes();
        let request = Request::from_parts(parts, body);
        if !(step.check)(&request) { return Err(state.fail(ScriptError::UnexpectedRequest)); }
        state.accepted(id)?;
        let reply = step.reply;
        if reply.holds.contains(&HoldPoint::Headers) {
            state.hold(id, HoldPoint::Headers)?.await
                .map_err(|_| state.fail(ScriptError::ReleaseDropped))?;
        }
        if reply.disconnect {
            state.complete(id, false)?;
            return Err(transport(ScriptError::Server));
        }
        let mut response = Response::new(ScriptBody {
            state: state.clone(), step: id, index: 0,
            frames: reply.frames.into(), holds: reply.holds.into_iter().collect(),
            pending: None, body_error: reply.body_error, done: false,
        });
        *response.status_mut() = reply.status;
        *response.headers_mut() = reply.headers;
        response.headers_mut().insert(http::header::CONNECTION, http::HeaderValue::from_static("close"));
        if response.body().frames.is_empty() && !response.body().body_error {
            state.complete(id, false)?;
            response.body_mut().done = true;
        }
        Ok(response)
    }

    struct ScriptBody {
        state: Arc<State>, step: usize, index: usize,
        frames: VecDeque<Bytes>, holds: HashSet<HoldPoint>,
        pending: Option<oneshot::Receiver<()>>, body_error: bool, done: bool,
    }
    impl Body for ScriptBody {
        type Data = Bytes;
        type Error = io::Error;
        fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
            if self.done { return Poll::Ready(None); }
            if let Err(error) = self.state.dispatch() {
                self.done = true; return Poll::Ready(Some(Err(error)));
            }
            let point = HoldPoint::Body(self.index);
            if self.pending.is_none() && self.holds.remove(&point) {
                match self.state.hold(self.step, point) {
                    Ok(receiver) => self.pending = Some(receiver),
                    Err(error) => { self.done = true; return Poll::Ready(Some(Err(error))); }
                }
            }
            if let Some(receiver) = self.pending.as_mut() {
                match Pin::new(receiver).poll(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Err(_)) => {
                        self.done = true;
                        return Poll::Ready(Some(Err(self.state.fail(ScriptError::ReleaseDropped))));
                    }
                    Poll::Ready(Ok(())) => self.pending = None,
                }
            }
            if let Some(frame) = self.frames.pop_front() {
                let index = self.index;
                self.index += 1;
                let emitted = {
                    let mut inner = self.state.lock();
                    self.state.emit(&mut inner, Event::BodyPolled { step: self.step, frame: index })
                };
                if let Err(error) = emitted {
                    self.done = true; return Poll::Ready(Some(Err(transport(error))));
                }
                // Completion means all scripted frames were emitted to Hyper,
                // not that any remote/provider payload or consumer is qualified.
                if self.frames.is_empty() && !self.body_error {
                    if let Err(error) = self.state.complete(self.step, false) {
                        self.done = true; return Poll::Ready(Some(Err(error)));
                    }
                    self.done = true;
                }
                return Poll::Ready(Some(Ok(Frame::data(frame))));
            }
            self.done = true;
            if self.body_error {
                if let Err(error) = self.state.complete(self.step, true) {
                    return Poll::Ready(Some(Err(error)));
                }
                return Poll::Ready(Some(Err(transport(ScriptError::Server))));
            }
            Poll::Ready(None)
        }
        fn is_end_stream(&self) -> bool { self.done }
        fn size_hint(&self) -> SizeHint {
            // Unknown length forces actual frame polling, including deliberate
            // errors/holds, and avoids pretending a held body is already EOF.
            SizeHint::default()
        }
    }
}

#[cfg(all(test,feature="native-tls",not(feature="__rustls")))]
mod keepalive_tests {
    use super::*;
    use tower_service::Service;
    use std::os::fd::AsRawFd;
    #[tokio::test(flavor="current_thread")]
    async fn tcp_keepalive_is_enabled_on_http_connections() {
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri=format!("http://{}/",listener.local_addr().unwrap()).parse().unwrap();
        let stream=tcp_connector().call(uri).await.unwrap();
        let mut enabled:libc::c_int=0;
        let mut length=std::mem::size_of_val(&enabled) as libc::socklen_t;
        assert_eq!(unsafe {libc::getsockopt(stream.inner().as_raw_fd(),libc::SOL_SOCKET,libc::SO_KEEPALIVE,
            (&mut enabled as *mut libc::c_int).cast(),&mut length)},0);
        assert_eq!(enabled,1);
        #[cfg(target_os="linux")]
        for (option, expected) in [(libc::TCP_KEEPIDLE,30),(libc::TCP_KEEPINTVL,5),(libc::TCP_KEEPCNT,3)] {
            let mut value:libc::c_int=0;
            assert_eq!(unsafe {libc::getsockopt(stream.inner().as_raw_fd(),libc::IPPROTO_TCP,option,
                (&mut value as *mut libc::c_int).cast(),&mut length)},0);
            assert_eq!(value,expected);
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn http_requests_reuse_one_connection_after_consuming_the_body() {
        use tokio::io::{AsyncReadExt,AsyncWriteExt};
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address=listener.local_addr().unwrap();
        let server=tokio::spawn(async move {
            let (mut stream,_)=listener.accept().await.unwrap();
            for _ in 0..2 {
                let mut request=Vec::new();
                while !request.ends_with(b"\r\n\r\n") {request.push(stream.read_u8().await.unwrap());}
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await.unwrap();
            }
        });
        let client=HttpClient::new(None);
        tokio::time::timeout(Duration::from_secs(3),async {
            for _ in 0..2 {
                let request=Request::builder().uri(format!("http://{address}/")).body(Bytes::new()).unwrap();
                let response=client.request_fut(request).unwrap().await.unwrap();
                assert_eq!(response.into_body().collect().await.unwrap().to_bytes(),Bytes::from_static(b"ok"));
            }
            server.await.unwrap();
        }).await.unwrap();
    }
}

#[cfg(all(test, feature = "native-tls", not(feature = "__rustls")))]
mod response_limit_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn reply(wire: Vec<u8>, auth: bool) -> Result<Bytes, Error> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            stream.write_all(&wire).await.unwrap();
        });
        let request = Request::builder()
            .uri(format!("http://{address}/"))
            .body(Bytes::new())
            .unwrap();
        let client = HttpClient::new(None);
        let response = tokio::time::timeout(Duration::from_secs(3), async {
            if auth {
                client.request_auth_body(request).await
            } else {
                client.request_body(request).await
            }
        })
        .await
        .unwrap();
        server.await.unwrap();
        response
    }

    #[tokio::test]
    async fn response_limit_covers_chunked_bodies_and_known_lengths() {
        let mut wire = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for _ in 0..256 {
            wire.extend_from_slice(b"1000\r\n");
            wire.extend_from_slice(&[42; 4096]);
            wire.extend_from_slice(b"\r\n");
        }
        let mut exact = wire.clone();
        exact.extend_from_slice(b"0\r\n\r\n");
        assert_eq!(
            reply(exact, false).await.unwrap().as_ref(),
            vec![42; 1024 * 1024].as_slice()
        );
        wire.extend_from_slice(b"1\r\nx\r\n0\r\n\r\n");
        assert_limit(reply(wire, false).await);
        // An excessive declared length must be rejected before waiting
        // for a body, even when it cannot fit a 32-bit usize.
        for length in [1_048_577_u64, 1 << 33] {
            let headers = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
            assert_limit(reply(headers.into_bytes(), false).await);
        }
    }

    fn assert_limit(result: Result<Bytes, Error>) {
        let err = result.unwrap_err();
        assert!(matches!(
            err.error.downcast_ref::<HttpClientError>(),
            Some(HttpClientError::ResponseTooLarge)
        ));
    }

    #[tokio::test]
    async fn auth_responses_have_a_smaller_budget_and_keep_transport_errors() {
        let mut wire = b"HTTP/1.1 200 OK\r\nContent-Length: 65536\r\n\r\n".to_vec();
        wire.extend_from_slice(&[42; 65536]);
        assert_eq!(reply(wire, true).await.unwrap().len(), 65536);
        let mut wire = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10000\r\n".to_vec();
        wire.extend_from_slice(&[42; 65536]);
        wire.extend_from_slice(b"\r\n1\r\nx\r\n0\r\n\r\n");
        assert_limit(reply(wire, true).await);
        let short = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nx".to_vec();
        let error = reply(short, true).await.unwrap_err();
        assert!(error.error.is::<hyper::Error>());
    }
}

#[test]
fn short_retry_peaks_across_five_thousand_devices() {
    use rand::{SeedableRng, rngs::StdRng};

    let mut rng = StdRng::seed_from_u64(20261212);
    for (floor_ms, ceiling_ms, bins) in [
        (1000, 10000, 10),
        (3000, 3500, 5),
        (9600, 10000, 4),
    ] {
        let floor = Duration::from_millis(floor_ms);
        let ceiling = Duration::from_millis(ceiling_ms);
        let mut counts = vec![0; bins];
        for _ in 0..5000 {
            let delay = retry_delay(floor, ceiling, &mut rng);
            assert!(delay > floor && delay <= ceiling);
            let offset = (delay - floor).as_millis() as usize;
            counts[(offset - 1) / 100] += 1;
        }
        let peak = *counts.iter().max().unwrap();
        println!("minimum {floor_ms} ms, ceiling {ceiling_ms} ms, peak {peak} per 100 ms");
        assert!(peak <= 6000 / bins);
    }
    let cap = RATE_LIMIT_MAX_WAIT;
    assert_eq!(retry_delay(cap, cap, &mut rng), cap);
}
