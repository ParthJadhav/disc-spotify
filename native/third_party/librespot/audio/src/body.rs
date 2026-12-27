//! Incremental audio response reader. Never collects a complete HTTP range.
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::Body;
use librespot_core::Error;
use std::time::Duration;

pub const MAX_AUDIO_FRAME_BYTES: usize = 64 * 1024;
const _: () = assert!(librespot_core::http_client::HTTP1_MAX_BUFFER <= MAX_AUDIO_FRAME_BYTES);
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

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::StreamBody;
    use hyper::body::Frame;
    use std::convert::Infallible;

    #[tokio::test]
    async fn priming_skips_empty_frames_and_counts_the_first_chunk_only_once() {
        let chunks = [b"".as_slice(), b"abc", b"", b"de", b"fgh"];
        for length in [7, 8, 9] {
            let frames = chunks.map(|chunk| Ok::<_, Infallible>(Frame::data(Bytes::from_static(chunk))));
            let body = StreamBody::new(futures_util::stream::iter(frames));
            let mut reader = AudioBodyReader::new(body, length, Duration::from_secs(1)).prime().await.unwrap();
            assert_eq!(reader.next_chunk().await.unwrap().unwrap(), "abc");
            assert_eq!(reader.next_chunk().await.unwrap().unwrap(), "de");
            if length == 7 {
                assert!(reader.next_chunk().await.is_err());
                continue;
            }
            assert_eq!(reader.next_chunk().await.unwrap().unwrap(), "fgh");
            if length == 8 {
                assert!(reader.next_chunk().await.unwrap().is_none());
            } else {
                assert!(reader.next_chunk().await.is_err());
            }
        }
    }
}
