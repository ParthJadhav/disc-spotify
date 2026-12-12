//! Bounded non-audio replies. Release each transport frame before polling
//! the next one, even if a small slice owns a much larger network buffer.
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::Body;
use zeroize::Zeroizing;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadError {
    Limit,
    Transport,
}

async fn fill(
    mut body: impl Body<Data = Bytes> + Unpin,
    limit: usize,
    out: &mut Vec<u8>,
) -> Result<(), ReadError> {
    let hint = body.size_hint().lower();
    if hint > limit as u64 {
        return Err(ReadError::Limit);
    }
    out.try_reserve_exact(hint as usize)
        .map_err(|_| ReadError::Limit)?;
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame.map_err(|_| ReadError::Transport)?.into_data() else {
            continue; // Trailers carry no body data.
        };
        if data.len() > limit - out.len() {
            return Err(ReadError::Limit);
        }
        let needed = out.len() + data.len();
        if needed > out.capacity() {
            // Grow geometrically for chunked replies, including non-power-of-two limits.
            let target = needed.max(out.capacity().saturating_mul(2)).min(limit);
            out.try_reserve_exact(target - out.len())
                .map_err(|_| ReadError::Limit)?;
        }
        out.extend_from_slice(&data);
    }
    Ok(())
}

pub(crate) async fn read(
    body: impl Body<Data = Bytes> + Unpin,
    limit: usize,
) -> Result<Bytes, ReadError> {
    let mut out = Vec::new();
    fill(body, limit, &mut out).await?;
    // The artwork cache accounts for payload bytes, not spare capacity.
    Ok(Bytes::from(out.into_boxed_slice()))
}

pub(crate) async fn read_private(
    body: impl Body<Data = Bytes> + Unpin,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>, ReadError> {
    // Small sign-in and profile replies only. Keep one allocation so a
    // resize cannot leave a discarded copy of the partial reply.
    let mut out = Zeroizing::new(Vec::new());
    out.try_reserve_exact(limit).map_err(|_| ReadError::Limit)?;
    fill(body, limit, &mut out).await?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::body::Frame;
    use std::{
        pin::Pin,
        sync::Arc,
        task::{Context, Poll},
    };

    // Model a short frame backed by a larger network read buffer.
    struct Packet {
        data: [u8; 1024],
        _alive: Arc<()>,
    }

    impl AsRef<[u8]> for Packet {
        fn as_ref(&self) -> &[u8] {
            &self.data[..64]
        }
    }

    struct Fragments {
        left: usize,
        peak: usize,
        alive: Arc<()>,
    }

    impl Body for Fragments {
        type Data = Bytes;
        type Error = std::io::Error;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
            if self.left == 0 {
                return Poll::Ready(None);
            }
            self.left -= 1;
            let packet = Packet {
                data: [self.left as u8; 1024],
                _alive: self.alive.clone(),
            };
            self.peak = self.peak.max(Arc::strong_count(&self.alive) - 1);
            Poll::Ready(Some(Ok(Frame::data(Bytes::from_owner(packet)))))
        }
    }

    #[tokio::test]
    async fn fragmented_search_releases_each_frame_before_reading_the_next() {
        let mut stream = Fragments {
            left: 8192,
            peak: 0,
            alive: Arc::new(()),
        };
        let data = read(&mut stream, 512 * 1024).await.unwrap();
        assert_eq!(data.len(), 512 * 1024);
        for (index, chunk) in data.chunks_exact(64).enumerate() {
            assert_eq!(chunk, &[(8191 - index) as u8; 64]);
        }
        println!(
            "peak {} retained frames, {} backing bytes",
            stream.peak,
            stream.peak * 1024
        );
        assert_eq!(stream.peak, 1);
        assert_eq!(Arc::strong_count(&stream.alive), 1);
    }

    #[tokio::test]
    async fn a_single_thumbnail_does_not_keep_the_network_buffer_alive() {
        let mut stream = Fragments {
            left: 1,
            peak: 0,
            alive: Arc::new(()),
        };
        let data = read(&mut stream, 32 * 1024).await.unwrap();
        assert_eq!(Arc::strong_count(&stream.alive), 1);
        assert_eq!(data.len(), 64);
    }

    #[tokio::test]
    async fn reject_declared_and_streamed_overflow_without_draining_the_body() {
        let mut declared = http_body_util::Full::new(Bytes::from_static(b"abcd"));
        assert_eq!(read(&mut declared, 3).await.unwrap_err(), ReadError::Limit);
        assert_eq!(declared.size_hint().exact(), Some(4));

        let mut stream = Fragments {
            left: 4,
            peak: 0,
            alive: Arc::new(()),
        };
        assert_eq!(read(&mut stream, 127).await.unwrap_err(), ReadError::Limit);
        assert_eq!(stream.left, 2);
        assert_eq!(Arc::strong_count(&stream.alive), 1);
        let exact = read_private(&mut stream, 128).await.unwrap();
        assert_eq!(exact.len(), 128);
        assert_eq!(stream.peak, 1);
        assert_eq!(Arc::strong_count(&stream.alive), 1);
    }
}
