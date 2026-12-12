use std::{collections::HashMap, io::Write, time::Duration};

use byteorder::{BigEndian, ByteOrder, WriteBytesExt};
use bytes::Bytes;
use thiserror::Error;
use tokio::sync::oneshot;

use crate::{Error, FileId, SpotifyId, packet::PacketType, util::SeqGenerator};

#[derive(Debug, Hash, PartialEq, Eq, Copy, Clone)]
pub struct AudioKey(pub [u8; 16]);

#[derive(Debug, Error)]
pub enum AudioKeyError {
    #[error("audio key error")]
    AesKey,
    #[error("audio key refused")]
    Refused(u16),
    #[error("other end of channel disconnected")]
    Channel,
    #[error("unexpected audio key packet")]
    Packet(u8),
    #[error("audio key sequence not pending")]
    Sequence(u32),
    #[error("audio key response timeout")]
    Timeout,
}

impl From<AudioKeyError> for Error {
    fn from(err: AudioKeyError) -> Self {
        match err {
            AudioKeyError::AesKey | AudioKeyError::Refused(_) => Error::unavailable(err),
            AudioKeyError::Channel => Error::aborted(err),
            AudioKeyError::Sequence(_) => Error::aborted(err),
            AudioKeyError::Packet(_) => Error::unimplemented(err),
            AudioKeyError::Timeout => Error::aborted(err),
        }
    }
}

component! {
    AudioKeyManager : AudioKeyManagerInner {
        sequence: SeqGenerator<u32> = SeqGenerator::new(0),
        pending: HashMap<u32, oneshot::Sender<Result<AudioKey, Error>>> = HashMap::new(),
    }
}

// Check the sequence prefix before reading it, and the exact body length before key/code reads.
fn parse_response(
    cmd: PacketType,
    data: &[u8],
) -> Result<(u32, Result<AudioKey, AudioKeyError>), AudioKeyError> {
    if data.len() < 4 {
        return Err(AudioKeyError::Packet(cmd as u8));
    }
    let seq = BigEndian::read_u32(&data[..4]);
    let response = match cmd {
        PacketType::AesKey if data.len() == 20 => {
            let mut key = [0u8; 16];
            key.copy_from_slice(&data[4..20]);
            Ok(AudioKey(key))
        }
        PacketType::AesKeyError if data.len() == 6 => {
            Err(AudioKeyError::Refused(BigEndian::read_u16(&data[4..6])))
        }
        PacketType::AesKey | PacketType::AesKeyError => Err(AudioKeyError::Packet(cmd as u8)),
        _ => return Err(AudioKeyError::Packet(cmd as u8)),
    };
    Ok((seq, response))
}

fn request_payload(seq: u32, track: SpotifyId, file: FileId) -> Result<Vec<u8>, Error> {
    let mut data: Vec<u8> = Vec::new();
    data.write_all(&file.0)?;
    data.write_all(&track.to_raw())?;
    data.write_u32::<BigEndian>(seq)?;
    data.write_u16::<BigEndian>(0x0000)?;
    Ok(data)
}

// Dispatch consumes successful requests. Every other exit, including dropping
// a future while switching tracks, must retire its slot as well.
struct PendingKey<'a> {
    manager: &'a AudioKeyManager,
    seq: u32,
}

impl Drop for PendingKey<'_> {
    fn drop(&mut self) {
        self.manager.lock(|inner| inner.pending.remove(&self.seq));
    }
}

impl AudioKeyManager {
    pub(crate) fn shutdown(&self) {
        self.lock(|inner| inner.pending.clear());
    }

    pub(crate) fn dispatch(&self, cmd: PacketType, data: Bytes) -> Result<(), Error> {
        let (seq, response) = parse_response(cmd, &data)?;
        let sender = self
            .lock(|inner| inner.pending.remove(&seq))
            .ok_or(AudioKeyError::Sequence(seq))?;
        sender
            .send(response.map_err(Error::from))
            .map_err(|_| AudioKeyError::Channel)?;
        Ok(())
    }

    pub async fn request(&self, track: SpotifyId, file: FileId) -> Result<AudioKey, Error> {
        let (tx, rx) = oneshot::channel();

        let seq = self.lock(move |inner| {
            let seq = inner.sequence.get();
            inner.pending.insert(seq, tx);
            seq
        });

        let _pending = PendingKey { manager: self, seq };
        self.send_key_request(seq, track, file)?;
        const KEY_RESPONSE_TIMEOUT: Duration = Duration::from_millis(1500);
        match tokio::time::timeout(KEY_RESPONSE_TIMEOUT, rx).await {
            Err(_) => {
                error!("Audio key response timeout");
                Err(AudioKeyError::Timeout.into())
            }
            Ok(k) => k?,
        }
    }

    fn send_key_request(&self, seq: u32, track: SpotifyId, file: FileId) -> Result<(), Error> {
        self.try_session()
            .ok_or(AudioKeyError::Channel)?
            .send_packet(PacketType::RequestKey, request_payload(seq, track, file)?)
    }
}

/// Pure packet/encoding checks; never constructs a session or sends a request.
pub fn fixture_checks() -> Result<u32, Error> {
    let mut checks = 0;
    let mut check = |passed: bool| -> Result<(), Error> {
        if !passed {
            return Err(Error::internal("audio_key_fixture_failed"));
        }
        checks += 1;
        Ok(())
    };
    let malformed_packet =
        |result: Result<(u32, Result<AudioKey, AudioKeyError>), AudioKeyError>| {
            matches!(
                result,
                Err(AudioKeyError::Packet(_)) | Ok((_, Err(AudioKeyError::Packet(_))))
            )
        };
    for length in [0, 1, 3, 4, 5, 6, 19, 21] {
        check(malformed_packet(parse_response(
            PacketType::AesKey,
            &vec![0x77; length],
        )))?;
    }
    for length in [0, 1, 3, 4, 5, 7, 20] {
        check(malformed_packet(parse_response(
            PacketType::AesKeyError,
            &vec![0x77; length],
        )))?;
    }
    check(matches!(
        parse_response(PacketType::Ping, &[0; 20]),
        Err(AudioKeyError::Packet(_))
    ))?;
    let mut key = vec![1, 2, 3, 4];
    key.extend([0x55; 16]);
    let (seq, result) = parse_response(PacketType::AesKey, &key)?;
    check(seq == 0x01020304 && result.is_ok_and(|key| key.0 == [0x55; 16]))?;
    for code in [0u16, 1, 2, u16::MAX] {
        let mut packet = vec![1, 2, 3, 4];
        packet.extend(code.to_be_bytes());
        let (seq, result) = parse_response(PacketType::AesKeyError, &packet)?;
        check(
            seq == 0x01020304
                && matches!(result, Err(AudioKeyError::Refused(value)) if value == code),
        )?;
        let error: Error = AudioKeyError::Refused(code).into();
        check(
            error.kind == crate::error::ErrorKind::Unavailable
                && matches!(error.error.downcast_ref::<AudioKeyError>(), Some(AudioKeyError::Refused(value)) if *value == code),
        )?;
    }
    let track = SpotifyId::from_raw(&[0x33; 16])?;
    let packet = request_payload(0x01020304, track, FileId([0x22; 20]))?;
    let mut expected = vec![0x22; 20];
    expected.extend([0x33; 16]);
    expected.extend([1, 2, 3, 4, 0, 0]);
    check(packet == expected && packet.len() == 42)?;
    Ok(checks)
}

#[cfg(test)]
mod session_limits {
    use super::*;
    use crate::session::{Session, test_session};

    async fn request(manager: &AudioKeyManager) -> Result<AudioKey, Error> {
        manager
            .request(SpotifyId::from_raw(&[1; 16])?, FileId([2; 20]))
            .await
    }

    #[tokio::test(start_paused = true)]
    async fn failed_submission_timeout_and_cancellation_release_the_slot() {
        let disconnected = Session::new(Default::default(), None);
        assert!(request(disconnected.audio_key()).await.is_err());
        assert!(disconnected.audio_key().lock(|s| s.pending.is_empty()));

        let (session, mut rx) = test_session();
        let manager = session.audio_key();
        for _ in 0..128 {
            let mut pending = Box::pin(request(manager));
            tokio::select! {
                result = &mut pending => panic!("unexpected completion: {result:?}"),
                packet = rx.recv() => assert!(packet.is_some()),
            }
            assert_eq!(manager.lock(|s| s.pending.len()), 1);
            drop(pending);
            assert!(manager.lock(|s| s.pending.is_empty()));
        }
        assert!(request(manager).await.is_err());
        assert!(manager.lock(|s| s.pending.is_empty()));
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_does_not_remove_a_live_request_and_shutdown_wakes_it() {
        let (session, mut rx) = test_session();
        let manager = session.audio_key();
        let mut a = Box::pin(request(manager));
        let mut b = Box::pin(request(manager));
        tokio::select! {
            biased;
            _ = &mut a => panic!(),
            _ = &mut b => panic!(),
            _ = rx.recv() => (),
        }
        drop(a);
        assert_eq!(manager.lock(|s| s.pending.len()), 1);
        assert!(
            manager
                .dispatch(PacketType::AesKey, vec![0; 20].into())
                .is_err()
        );
        let mut reply = vec![0; 20];
        reply[3] = 1;
        manager.dispatch(PacketType::AesKey, reply.into()).unwrap();
        assert!(b.await.is_ok());
        assert!(manager.lock(|s| s.pending.is_empty()));
        rx.recv().await.unwrap();
        let mut c = Box::pin(request(manager));
        tokio::select! {
            _ = &mut c => panic!(),
            _ = rx.recv() => (),
        }
        let start = tokio::time::Instant::now();
        session.shutdown();
        assert!(c.await.is_err());
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(manager.lock(|s| s.pending.is_empty()));
    }
}
