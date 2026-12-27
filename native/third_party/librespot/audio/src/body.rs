//! Incremental audio response reader. Never collects a complete HTTP range.
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::Body;
use librespot_core::Error;
use std::time::Duration;

pub const MAX_AUDIO_FRAME_BYTES: usize = 64 * 1024;
pub const AUDIO_DATA_QUEUE_CAPACITY: usize = 4;

pub struct AudioBodyReader<B> {
    body: B,
    first: Option<Bytes>,
    remaining: usize,
    idle_timeout: Duration,
}

impl<B: Body<Data = Bytes> + Unpin> AudioBodyReader<B>
where
    B::Error: std::error::Error + Send + Sync + 'static,
{
    pub fn new(body: B, length: usize, idle_timeout: Duration) -> Self {
        Self {
            body,
            first: None,
            remaining: length,
            idle_timeout,
        }
    }

    /// Require actual progress before committing to an initial CDN response.
    /// Keep just one checked frame for the normal bounded writer.
    pub(crate) async fn prime(mut self) -> Result<Self, Error> {
        self.first = Some(self.next_chunk().await?
            .ok_or_else(|| Error::data_loss("empty initial audio range"))?);
        Ok(self)
    }

    pub async fn next_chunk(&mut self) -> Result<Option<Bytes>, Error> {
        if let Some(first) = self.first.take() {
            return Ok(Some(first));
        }
        let deadline = tokio::time::Instant::now() + self.idle_timeout;
        loop {
            let frame = tokio::time::timeout_at(deadline, self.body.frame())
                .await
                .map_err(|_| Error::deadline_exceeded("audio response stalled"))?;
            let Some(frame) = frame else {
                return if self.remaining == 0 {
                    Ok(None)
                } else {
                    Err(Error::unavailable(
                        "audio response ended before requested length",
                    ))
                };
            };
            let frame = frame.map_err(Error::unavailable)?;
            if let Ok(bytes) = frame.into_data() {
                if bytes.len() > MAX_AUDIO_FRAME_BYTES || bytes.len() > self.remaining {
                    return Err(Error::data_loss(
                        "audio response exceeds frame or range bound",
                    ));
                }
                self.remaining -= bytes.len();
                if !bytes.is_empty() {
                    return Ok(Some(bytes));
                }
            }
        }
    }
}
