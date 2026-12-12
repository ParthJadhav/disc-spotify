//! Bounded, non-audio Spotify artwork. No provider identifiers are serialized.
use bytes::Bytes;
use librespot_core::Session;
use librespot_protocol::metadata::{ImageGroup, image::Size};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
    time::Duration,
};
use tokio::{task::JoinHandle, time::Instant};

const CACHE_LIMIT: usize = 384 * 1024;
const CACHE_ENTRIES: usize = 128;
pub(crate) const CHUNK: usize = 3072;
const TEMPLATE: &str = "https://i.scdn.co/image/{file_id}";
type ArtResult<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct ImagePair {
    small: Option<[u8; 20]>,
    default: Option<[u8; 20]>,
}
impl ImagePair {
    pub fn from_group(group: Option<&ImageGroup>) -> Self {
        let mut pair = Self::default();
        let mut conflict = [false; 2];
        let Some(group) = group else { return pair };
        if group.image.len() > 16 {
            return pair;
        }
        for image in &group.image {
            let slot = match image.size.as_ref().and_then(|s| s.enum_value().ok()) {
                Some(Size::SMALL) => Some((0, 64)),
                Some(Size::DEFAULT) => Some((1, 300)),
                None if image.size.is_none()
                    && image.width == Some(64)
                    && image.height == Some(64) =>
                {
                    Some((0, 64))
                }
                None if image.size.is_none()
                    && image.width == Some(300)
                    && image.height == Some(300) =>
                {
                    Some((1, 300))
                }
                _ => None,
            };
            let Some((index, side)) = slot else { continue };
            if image.width.is_some_and(|w| w != side) || image.height.is_some_and(|h| h != side) {
                continue;
            }
            let Some(raw) = image.file_id.as_deref() else {
                continue;
            };
            let Ok(id) = <[u8; 20]>::try_from(raw) else {
                continue;
            };
            if id == [0; 20] {
                continue;
            }
            let target = if index == 0 {
                &mut pair.small
            } else {
                &mut pair.default
            };
            if target.is_some_and(|old| old != id) {
                conflict[index] = true;
            }
            *target = Some(id);
        }
        if conflict[0] {
            pair.small = None;
        }
        if conflict[1] {
            pair.default = None;
        }
        pair
    }
    fn file(self, size: u16) -> Option<[u8; 20]> {
        match size {
            64 => self.small,
            300 => self.default,
            _ => None,
        }
    }
    fn empty(self) -> bool {
        self.small.is_none() && self.default.is_none()
    }
}
fn cap(size: u16) -> ArtResult<usize> {
    match size {
        64 => Ok(32768),
        300 => Ok(98304),
        _ => Err("invalid_request"),
    }
}
fn hex(raw: &[u8]) -> String {
    raw.iter().map(|b| format!("{b:02x}")).collect()
}
fn hex32(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn non_null<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Command {
    ArtGet,
    ArtCancel,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub v: u8,
    command: Command,
    pub instance_id: String,
    pub generation: u64,
    pub art_epoch: u64,
    #[serde(default, deserialize_with = "non_null")]
    image_id: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    size: Option<u16>,
    #[serde(default, deserialize_with = "non_null")]
    offset: Option<u32>,
    request_id: u64,
}
impl Request {
    pub fn validate(&self) -> ArtResult<()> {
        if !matches!(self.v,7|8) || !hex32(&self.instance_id) {
            return Err("invalid_request");
        }
        match self.command {
            Command::ArtGet
                if self.image_id.as_deref().is_some_and(hex32)
                    && self.size.is_some_and(|s| cap(s).is_ok())
                    && self
                        .offset
                        .is_some_and(|o| o as usize % CHUNK == 0 && o < 98304)
                    && (self.offset == Some(0) || self.request_id > 0) =>
            {
                Ok(())
            }
            Command::ArtCancel
                if self.image_id.is_none()
                    && self.size.is_none()
                    && self.offset.is_none()
                    && self.request_id > 0 =>
            {
                Ok(())
            }
            _ => Err("invalid_request"),
        }
    }
}
pub fn parse(raw: &[u8]) -> Option<ArtResult<Request>> {
    if raw.len() > 511 {
        return None;
    }
    let value: Value = serde_json::from_slice(raw).ok()?;
    if !matches!(
        value.get("command").and_then(Value::as_str),
        Some("art_get" | "art_cancel")
    ) {
        return None;
    }
    Some(
        serde_json::from_slice::<Request>(raw)
            .map_err(|_| "invalid_request")
            .and_then(|r| {
                r.validate()?;
                Ok(r)
            }),
    )
}
// A reply owns a shared slice of the cached bytes. Base64 and JSON encoding
// happen after handing the player lock back to the actor.
#[derive(serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Art {
    Unavailable,
    Pending { request_id: u64 },
    Ready {
        request_id: u64,
        image_id: String,
        size: u16,
        total_bytes: usize,
        offset: usize,
        #[serde(serialize_with = "encode_chunk")]
        data_b64: Bytes,
        eof: bool,
    },
}
fn encode_chunk<S: serde::Serializer>(body: &Bytes, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&openssl::base64::encode_block(body))
}

#[derive(serde::Serialize)]
pub struct Response {
    v: u8,
    ok: bool,
    accepted: bool,
    error: Option<&'static str>,
    art: Option<Art>,
}
impl Response {
    pub fn encode(self) -> serde_json::Result<Vec<u8>> {
        // Leave room for the fixed fields, the request ID and the final newline.
        let capacity = match &self.art {
            Some(Art::Ready { data_b64, .. }) => 256 + 4 * data_b64.len().div_ceil(3),
            _ => 128,
        };
        let mut bytes = Vec::with_capacity(capacity);
        serde_json::to_writer(&mut bytes, &self)?;
        Ok(bytes)
    }
}
pub fn envelope(v: u8, result: ArtResult<Art>) -> Response {
    Response {
        v: if v == 8 { 8 } else { 7 },
        ok: result.is_ok(),
        accepted: false,
        error: result.as_ref().err().copied(),
        art: result.ok(),
    }
}

pub struct Visible {
    rows: Vec<ImagePair>,
    context: ImagePair,
    now: Option<ImagePair>,
    playback_generation: u64,
}

#[derive(serde::Serialize)]
pub struct Manifest {
    epoch:u64, rows:Vec<ManifestImage>, context:Option<ManifestImage>, now:Option<ManifestImage>,
}
#[derive(serde::Serialize)]
struct ManifestImage {
    image_id:String, small:bool, default:bool,
    #[serde(skip_serializing_if="Option::is_none")] index:Option<usize>,
    #[serde(skip_serializing_if="Option::is_none")] playback_generation:Option<u64>,
}
impl ManifestImage {
    fn new(reference:Reference)->Self {
        Self{image_id:reference.id,small:reference.pair.small.is_some(),default:reference.pair.default.is_some(),index:None,playback_generation:None}
    }
}
#[derive(Clone)]
struct Reference {
    pair: ImagePair,
    id: String,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    file: [u8; 20],
    size: u16,
}
struct Cached {
    key: Key,
    body: Bytes,
}
struct Transfer {
    id: u64,
    key: Key,
    handle: String,
    body: Option<Bytes>,
    error: Option<&'static str>,
    touched: Instant,
}
struct Download {
    transfer: u64,
    epoch: u64,
    generation: u64,
    task: JoinHandle<ArtResult<Bytes>>,
}
#[derive(Clone, Copy)]
struct Selected {
    pair: ImagePair,
    before: u64,
    bound: Option<u64>,
}
pub struct Engine {
    pub enabled: bool,
    epoch: u64,
    generation: u64,
    next: u64,
    refs: Vec<Reference>,
    cache: VecDeque<Cached>,
    transfer: Option<Transfer>,
    download: Option<Download>,
    selected: Option<Selected>,
}
impl Engine {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            epoch: 1,
            generation: 0,
            next: 0,
            refs: Vec::new(),
            cache: VecDeque::new(),
            transfer: None,
            download: None,
            selected: None,
        }
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn reset(&mut self) {
        self.cancel();
        self.refs.clear();
        self.cache.clear();
        self.selected = None;
        if let Some(next) = self.epoch.checked_add(1) {
            self.epoch = next;
        } else {
            self.enabled = false;
        }
    }
    pub fn navigate(&mut self, generation: u64) {
        if generation != self.generation {
            self.cancel();
            self.refs.clear();
            self.generation = generation;
        }
    }
    pub fn selected(&mut self, pair: ImagePair, before: u64) {
        self.selected = (!pair.empty()).then_some(Selected {
            pair,
            before,
            bound: None,
        });
    }
    pub fn cancel(&mut self) {
        if let Some(job) = &self.download {
            job.task.abort();
        }
        self.transfer = None;
    }
    pub fn take_shutdown(&mut self) -> Option<JoinHandle<ArtResult<Bytes>>> {
        self.reset();
        self.download.take().map(|job| job.task)
    }
    fn cached_bytes(&self) -> usize {
        self.cache.iter().map(|c| c.body.len()).sum()
    }
    fn reserve(&mut self, want: usize) -> ArtResult<()> {
        if want > CACHE_LIMIT {
            return Err("art_limit");
        }
        let mut used = self.cached_bytes();
        while used > CACHE_LIMIT - want {
            used -= self.cache.pop_front().ok_or("art_limit")?.body.len();
        }
        Ok(())
    }
    fn reap(&mut self) {
        if !self.download.as_ref().is_some_and(|d| d.task.is_finished()) {
            return;
        }
        let mut job = self.download.take().unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let result = match Pin::new(&mut job.task).poll(&mut cx) {
            Poll::Ready(value) => value,
            Poll::Pending => {
                self.download = Some(job);
                return;
            }
        };
        let current = job.epoch == self.epoch
            && job.generation == self.generation
            && self.transfer.as_ref().is_some_and(|t| t.id == job.transfer);
        if !current {
            return;
        }
        match result {
            Ok(Ok(body)) => {
                let transfer = self.transfer.as_mut().unwrap();
                // Capacity was reserved before download; no other insertion occurs meanwhile.
                if self.cache.iter().map(|c| c.body.len()).sum::<usize>() + body.len() > CACHE_LIMIT
                {
                    transfer.error = Some("art_limit");
                    return;
                }
                // Even a very small thumbnail needs a key and allocation metadata.
                if self.cache.len() == CACHE_ENTRIES {
                    self.cache.pop_front();
                }
                self.cache.push_back(Cached {
                    key: transfer.key,
                    body: body.clone(),
                });
                transfer.body = Some(body);
            }
            Ok(Err(error)) => self.transfer.as_mut().unwrap().error = Some(error),
            Err(_) => self.transfer.as_mut().unwrap().error = Some("art_unavailable"),
        }
    }
    fn reference(&mut self, pair: ImagePair) -> Option<Reference> {
        if pair.empty() {
            return None;
        }
        if let Some(found) = self.refs.iter().find(|r| r.pair == pair) {
            return Some(found.clone());
        }
        if self.refs.len() >= super::ROWS+2 {
            return None;
        }
        let mut random = [0; 16];
        openssl::rand::rand_bytes(&mut random).ok()?;
        let id = hex(&random);
        if self.refs.iter().any(|r| r.id == id) {
            return None;
        }
        let value = Reference { pair, id };
        self.refs.push(value.clone());
        Some(value)
    }
    pub fn manifest(&mut self,generation:u64,rows:&[ImagePair],context:ImagePair,playback_generation:u64,active:bool,failed:bool)->Value {
        let visible = self.refresh_visible(generation, rows.to_vec(), context, playback_generation, active, failed);
        serde_json::to_value(self.manifest_snapshot(visible)).expect("manifest serialization")
    }
    // Every chunk needs a fresh authorization check. Only a manifest response
    // may create new handles, clone IDs or allocate the wire representation.
    pub fn refresh_visible(
        &mut self,
        generation: u64,
        mut rows: Vec<ImagePair>,
        context: ImagePair,
        playback_generation: u64,
        active: bool,
        failed: bool,
    ) -> Visible {
        self.navigate(generation);
        self.reap();
        if self
            .transfer
            .as_ref()
            .is_some_and(|t| t.touched.elapsed() >= Duration::from_secs(10))
        {
            self.cancel();
        }
        let now = match self.selected.as_mut() {
            Some(s) if !failed => {
                if s.bound.is_none() && playback_generation != s.before && active {
                    s.bound = Some(playback_generation);
                }
                if s.bound == Some(playback_generation) && active {
                    Some(s.pair)
                } else {
                    None
                }
            }
            _ => None,
        };
        if failed
            || self.selected.as_ref().is_some_and(|s| {
                s.bound.is_some() && (s.bound != Some(playback_generation) || !active)
            })
        {
            self.selected = None;
        }
        rows.truncate(super::ROWS);
        self.refs.retain(|r| r.pair == context || Some(r.pair) == now || rows.contains(&r.pair));
        if self
            .transfer
            .as_ref()
            .is_some_and(|t| !self.refs.iter().any(|r| r.id == t.handle))
        {
            self.cancel();
        }
        Visible { rows, context, now, playback_generation }
    }
    pub fn manifest_snapshot(&mut self, visible: Visible) -> Manifest {
        let Visible { rows, context, now, playback_generation } = visible;
        let mut output = Vec::with_capacity(rows.len());
        for (index, pair) in rows.iter().enumerate() {
            if let Some(r) = self.reference(*pair) {
                let mut v = ManifestImage::new(r);
                v.index = Some(index);
                output.push(v);
            }
        }
        let context = self.reference(context).map(ManifestImage::new);
        let now = now.and_then(|p| self.reference(p)).map(|r| {
            let mut v = ManifestImage::new(r);
            v.playback_generation = Some(playback_generation);
            v
        });
        Manifest{epoch:self.epoch,rows:output,context,now}
    }
    pub fn request(&mut self, request: &Request, session: Option<&Session>) -> ArtResult<Art> {
        request.validate()?;
        self.reap();
        if !self.enabled {
            return Err("art_unavailable");
        }
        if request.art_epoch != self.epoch {
            return Err("stale_art");
        }
        if request.generation != self.generation {
            return Err("stale_catalog");
        }
        if request.command == Command::ArtCancel {
            if self
                .transfer
                .as_ref()
                .is_none_or(|t| t.id != request.request_id)
            {
                return Err("stale_art");
            }
            self.cancel();
            return Ok(Art::Unavailable);
        }
        let handle = request.image_id.as_deref().unwrap();
        let size = request.size.unwrap();
        let offset = request.offset.unwrap() as usize;
        let file = self
            .refs
            .iter()
            .find(|r| r.id == handle)
            .and_then(|r| r.pair.file(size))
            .ok_or("art_unavailable")?;
        let key = Key { file, size };
        if self
            .transfer
            .as_ref()
            .is_some_and(|t| t.touched.elapsed() >= Duration::from_secs(10))
        {
            self.cancel();
        }
        if let Some(transfer) = &self.transfer {
            if transfer.handle != handle || transfer.key != key {
                return Err("busy");
            }
            if request.request_id != 0 && request.request_id != transfer.id {
                return Err("stale_art");
            }
        } else {
            if offset != 0 || request.request_id != 0 {
                return Err("stale_art");
            }
            if self.download.is_some() {
                return Err("busy");
            }
            let id = self.next.checked_add(1).ok_or("art_limit")?;
            self.next = id;
            let cached = self
                .cache
                .iter()
                .position(|entry| entry.key == key)
                .and_then(|index| self.cache.remove(index));
            let body = if let Some(cached) = cached {
                let body = cached.body.clone();
                self.cache.push_back(cached);
                Some(body)
            } else {
                None
            };
            if body.is_none() {
                self.reserve(cap(size)?)?;
                let session = session
                    .filter(|s| !s.is_invalid())
                    .ok_or("art_unavailable")?
                    .clone();
                let runtime =
                    tokio::runtime::Handle::try_current().map_err(|_| "art_unavailable")?;
                let task = runtime.spawn(fetch(session, key));
                self.download = Some(Download {
                    transfer: id,
                    epoch: self.epoch,
                    generation: self.generation,
                    task,
                });
            }
            self.transfer = Some(Transfer {
                id,
                key,
                handle: handle.into(),
                body,
                error: None,
                touched: Instant::now(),
            });
        }
        let transfer = self.transfer.as_mut().unwrap();
        transfer.touched = Instant::now();
        if let Some(error) = transfer.error {
            return Err(error);
        }
        let Some(body) = &transfer.body else {
            return Ok(Art::Pending { request_id: transfer.id });
        };
        if offset >= body.len() {
            return Err("invalid_request");
        }
        let end = (offset + CHUNK).min(body.len());
        let reply = Art::Ready {
            request_id: transfer.id,
            image_id: transfer.handle.clone(),
            size,
            total_bytes: body.len(),
            offset,
            data_b64: body.slice(offset..end),
            eof: end == body.len(),
        };
        if end == body.len() {
            self.transfer = None;
        }
        Ok(reply)
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.cancel();
    }
}
fn image_url(template: Option<&str>, file: &[u8; 20]) -> ArtResult<String> {
    if template.unwrap_or(TEMPLATE) != TEMPLATE {
        return Err("art_unavailable");
    }
    Ok(TEMPLATE.replace("{file_id}", &hex(file)))
}
fn image_request(template: Option<&str>, key: Key) -> ArtResult<hyper::Request<Bytes>> {
    let url = image_url(template, &key.file)?;
    hyper::Request::builder()
        .method("GET")
        .uri(url)
        .header("Accept", "image/jpeg,image/png")
        .header("Accept-Encoding", "identity")
        .body(Bytes::new())
        .map_err(|_| "art_unavailable")
}
fn dimensions(body: &[u8]) -> Option<(u16, u16)> {
    if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        if body.len() < 33 || body[8..12] != 13u32.to_be_bytes() || &body[12..16] != b"IHDR" {
            return None;
        }
        return Some((
            u16::try_from(u32::from_be_bytes(body[16..20].try_into().ok()?)).ok()?,
            u16::try_from(u32::from_be_bytes(body[20..24].try_into().ok()?)).ok()?,
        ));
    }
    if !body.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut at = 2;
    while at + 4 <= body.len() {
        if body[at] != 0xff {
            return None;
        }
        while at < body.len() && body[at] == 0xff {
            at += 1;
        }
        let marker = *body.get(at)?;
        at += 1;
        if matches!(marker, 0 | 0xd8 | 0xd9 | 0xda) {
            return None;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let length = u16::from_be_bytes(body.get(at..at + 2)?.try_into().ok()?) as usize;
        if length < 2 || at + length > body.len() {
            return None;
        }
        if matches!(marker, 0xc0 | 0xc1 | 0xc2) {
            if length < 8 {
                return None;
            }
            return Some((
                u16::from_be_bytes(body[at + 5..at + 7].try_into().ok()?),
                u16::from_be_bytes(body[at + 3..at + 5].try_into().ok()?),
            ));
        }
        at += length;
    }
    None
}
fn check_image(body: &[u8], size: u16, content_type: &str) -> ArtResult<()> {
    if body.is_empty() || body.len() > cap(size)? {
        return Err("art_limit");
    }
    let mime = content_type.split(';').next().unwrap_or("").trim();
    if !(mime == "image/jpeg" && body.starts_with(&[0xff, 0xd8])
        || mime == "image/png" && body.starts_with(b"\x89PNG\r\n\x1a\n"))
    {
        return Err("art_unavailable");
    }
    if dimensions(body) != Some((size, size)) {
        return Err("art_unavailable");
    }
    Ok(())
}
async fn fetch(session: Session, key: Key) -> ArtResult<Bytes> {
    let work = async {
        if session.is_invalid() {
            return Err("art_unavailable");
        }
        let template = session.get_user_attribute("image-url");
        let request = image_request(template.as_deref(), key)?;
        let response = session
            .http_client()
            .request_once_with_cooldown(request)
            .await
            .map_err(|_| "art_unavailable")?;
        if response.status() != hyper::StatusCode::OK {
            return Err("art_unavailable");
        }
        if response
            .headers()
            .get("content-encoding")
            .is_some_and(|h| h.as_bytes() != b"identity")
        {
            return Err("art_unavailable");
        }
        let limit = cap(key.size)?;
        if let Some(length) = response.headers().get("content-length") {
            let length = length
                .to_str()
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or("art_unavailable")?;
            if length == 0 || length > limit {
                return Err("art_limit");
            }
        }
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .filter(|s| s.len() <= 80)
            .ok_or("art_unavailable")?
            .to_owned();
        let body = crate::response_body::read(response.into_body(), limit)
            .await
            .map_err(|_| "art_limit")?;
        check_image(&body, key.size, &mime)?;
        if session.is_invalid() {
            return Err("art_unavailable");
        }
        Ok(body)
    };
    tokio::time::timeout(Duration::from_secs(5), work)
        .await
        .map_err(|_| "art_unavailable")?
}
#[cfg(test)]
#[path = "artwork_tests.rs"]
mod tests;

#[cfg(test)]
impl Engine {
    pub(crate) fn reference_count(&self) -> usize {
        self.refs.len()
    }

    pub(crate) fn seed_cover(&mut self, body: Bytes) {
        self.cache.push_back(Cached {
            key: Key { file: [1; 20], size: 64 },
            body,
        });
    }
}
