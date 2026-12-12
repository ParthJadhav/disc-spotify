use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use byteorder::{BigEndian, ByteOrder};
use bytes::Bytes;
use futures_util::FutureExt;
use protobuf::Message;
use tokio::sync::{mpsc, oneshot};

use crate::{Error, packet::PacketType, protocol, util::SeqGenerator};

mod types;
pub use self::types::*;

mod sender;
pub use self::sender::MercurySender;

component! {
    MercuryManager : MercuryManagerInner {
        sequence: SeqGenerator<u64> = SeqGenerator::new(0),
        pending: HashMap<Vec<u8>, MercuryPending> = HashMap::new(),
        events: VecDeque<(Vec<u8>, MercuryPending)> = VecDeque::new(),
        subscriptions: Vec<(String, mpsc::UnboundedSender<MercuryResponse>)> = Vec::new(),
        invalid: bool = false,
    }
}

// The DISC uses Mercury for short requests. Bound aggregate response data
// independently of the write queue, which may drain before any reply arrives.
const MAX_PENDING: usize = 16;
const MAX_PARTIAL_EVENTS: usize = 4;
const MAX_REPLY_BYTES: usize = 256 * 1024;
const MAX_PARTS: usize = 256;

pub struct MercuryPending {
    bytes: usize,
    parts: Vec<Vec<u8>>,
    partial: Option<Vec<u8>>,
    callback: Option<oneshot::Sender<Result<MercuryResponse, Error>>>,
}

pub struct MercuryFuture<T> {
    receiver: oneshot::Receiver<Result<T, Error>>,
    manager: MercuryManager,
    seq: Vec<u8>,
}

impl<T> Drop for MercuryFuture<T> {
    fn drop(&mut self) {
        self.manager.lock(|inner| inner.pending.remove(&self.seq));
    }
}

impl<T> Future for MercuryFuture<T> {
    type Output = Result<T, Error>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.receiver.poll_unpin(cx)?
    }
}

impl MercuryManager {
    fn next_seq(&self) -> Vec<u8> {
        let mut seq = vec![0u8; 8];
        BigEndian::write_u64(&mut seq, self.lock(|inner| inner.sequence.get()));
        seq
    }

    fn request(&self, req: MercuryRequest) -> Result<MercuryFuture<MercuryResponse>, Error> {
        let (tx, rx) = oneshot::channel();

        let pending = MercuryPending {
            bytes: 0,
            parts: Vec::new(),
            partial: None,
            callback: Some(tx),
        };

        let seq = self.next_seq();
        let cmd = req.method.command();
        let data = req.encode(&seq)?;
        self.lock(|inner| {
            if inner.invalid {
                return Err(Error::unavailable("Mercury session closed"));
            }
            if inner.pending.len() >= MAX_PENDING {
                return Err(Error::resource_exhausted(
                    "too many pending Mercury requests",
                ));
            }
            inner.pending.insert(seq.clone(), pending);
            Ok(())
        })?;

        let request = MercuryFuture {
            receiver: rx,
            manager: self.clone(),
            seq,
        };
        self.try_session()
            .ok_or(MercuryError::Channel)?
            .send_packet(cmd, data)?;
        Ok(request)
    }

    pub fn get<T: Into<String>>(&self, uri: T) -> Result<MercuryFuture<MercuryResponse>, Error> {
        self.request(MercuryRequest {
            method: MercuryMethod::Get,
            uri: uri.into(),
            content_type: None,
            payload: Vec::new(),
        })
    }

    pub fn send<T: Into<String>>(
        &self,
        uri: T,
        data: Vec<u8>,
    ) -> Result<MercuryFuture<MercuryResponse>, Error> {
        self.request(MercuryRequest {
            method: MercuryMethod::Send,
            uri: uri.into(),
            content_type: None,
            payload: vec![data],
        })
    }

    pub fn sender<T: Into<String>>(&self, uri: T) -> MercurySender {
        MercurySender::new(self.clone(), uri.into())
    }

    pub fn subscribe<T: Into<String>>(
        &self,
        uri: T,
    ) -> impl Future<Output = Result<mpsc::UnboundedReceiver<MercuryResponse>, Error>> + 'static
    {
        let uri = uri.into();
        let request = self.request(MercuryRequest {
            method: MercuryMethod::Sub,
            uri: uri.clone(),
            content_type: None,
            payload: Vec::new(),
        });

        let manager = self.clone();
        async move {
            let response = request?.await?;

            let (tx, rx) = mpsc::unbounded_channel();

            manager.lock(move |inner| {
                if !inner.invalid {
                    debug!("subscribed uri={} count={}", uri, response.payload.len());
                    if !response.payload.is_empty() {
                        // Old subscription protocol, watch the provided list of URIs
                        for sub in response.payload {
                            match protocol::pubsub::Subscription::parse_from_bytes(&sub) {
                                Ok(mut sub) => {
                                    let sub_uri = sub.take_uri();

                                    debug!("subscribed sub_uri={sub_uri}");

                                    inner.subscriptions.push((sub_uri, tx.clone()));
                                }
                                Err(e) => {
                                    error!("could not subscribe to {uri}: {e}");
                                }
                            }
                        }
                    } else {
                        // New subscription protocol, watch the requested URI
                        inner.subscriptions.push((uri, tx));
                    }
                }
            });

            Ok(rx)
        }
    }

    pub fn listen_for<T: Into<String>>(
        &self,
        uri: T,
    ) -> impl Future<Output = mpsc::UnboundedReceiver<MercuryResponse>> + 'static {
        let uri = uri.into();

        let manager = self.clone();
        async move {
            let (tx, rx) = mpsc::unbounded_channel();

            manager.lock(move |inner| {
                if !inner.invalid {
                    debug!("listening to uri={uri}");
                    inner.subscriptions.push((uri, tx));
                }
            });

            rx
        }
    }

    pub(crate) fn dispatch(&self, cmd: PacketType, mut data: Bytes) -> Result<(), Error> {
        let seq = Self::parse_part(&mut data)?.to_vec();

        // Keep each reservation through assembly. Only one AP frame is
        // processed under the lock. Protobuf decoding and notification happen
        // outside it. Events have no owning future, so keep them separately.
        let complete = self.lock(|inner| -> Result<Option<MercuryPending>, Error> {
            if inner.invalid {
                return Err(MercuryError::Channel.into());
            }
            let event = matches!(cmd, PacketType::MercuryEvent);
            let mut pending = if event {
                inner
                    .events
                    .iter()
                    .position(|(id, _)| *id == seq)
                    .and_then(|index| inner.events.remove(index))
                    .map(|(_, pending)| pending)
                    .unwrap_or(MercuryPending {
                        bytes: 0,
                        parts: Vec::new(),
                        partial: None,
                        callback: None,
                    })
            } else {
                inner
                    .pending
                    .remove(&seq)
                    .ok_or(MercuryError::Command(cmd))?
            };
            if Self::append_packet(&mut pending, data)? {
                return Ok(Some(pending));
            }
            if event {
                if inner.events.len() == MAX_PARTIAL_EVENTS {
                    inner.events.pop_front();
                }
                inner.events.push_back((seq, pending));
            } else {
                inner.pending.insert(seq, pending);
            }
            Ok(None)
        })?;
        if let Some(pending) = complete {
            self.complete_request(cmd, pending)?;
        }
        Ok(())
    }

    fn append_packet(pending: &mut MercuryPending, mut data: Bytes) -> Result<bool, Error> {
        if data.len() < 3 {
            return Err(Error::data_loss("incomplete Mercury packet"));
        }
        let flags = data.split_to(1)[0];
        let count = BigEndian::read_u16(&data.split_to(2)) as usize;
        if flags > 2 || (flags != 1 && count == 0) {
            return Err(Error::data_loss("invalid Mercury fragment"));
        }
        if pending.parts.len() + count > MAX_PARTS {
            return Err(Error::resource_exhausted("too many Mercury parts"));
        }
        for i in 0..count {
            let bytes = Self::parse_part(&mut data)?;
            pending.bytes += bytes.len();
            if pending.bytes > MAX_REPLY_BYTES {
                return Err(Error::resource_exhausted("Mercury reply too large"));
            }
            let mut part = pending.partial.take().unwrap_or_default();
            part.extend_from_slice(&bytes);
            if i == count - 1 && flags == 2 {
                pending.partial = Some(part);
            } else {
                pending.parts.push(part);
            }
        }

        if flags == 1 && (pending.parts.is_empty() || pending.partial.is_some()) {
            return Err(Error::data_loss("incomplete Mercury reply"));
        }
        Ok(flags == 1)
    }

    fn parse_part(data: &mut Bytes) -> Result<Bytes, Error> {
        if data.len() < 2 {
            return Err(Error::data_loss("missing Mercury length"));
        }
        let size = BigEndian::read_u16(&data.split_to(2)) as usize;
        if size > data.len() {
            return Err(Error::data_loss("truncated Mercury part"));
        }
        Ok(data.split_to(size))
    }

    fn complete_request(&self, cmd: PacketType, mut pending: MercuryPending) -> Result<(), Error> {
        let header_data = pending.parts.remove(0);
        let header = protocol::mercury::Header::parse_from_bytes(&header_data)?;

        let response = MercuryResponse {
            uri: header.uri().to_string(),
            status_code: header.status_code(),
            payload: pending.parts,
        };

        let status_code = response.status_code;
        if status_code >= 500 {
            error!("error {} for uri {}", status_code, response.uri);
            Err(MercuryError::Response(response).into())
        } else if status_code >= 400 {
            error!("error {} for uri {}", status_code, response.uri);
            if let Some(cb) = pending.callback {
                cb.send(Err(MercuryError::Response(response.clone()).into()))
                    .map_err(|_| MercuryError::Channel)?;
            }
            Err(MercuryError::Response(response).into())
        } else if let PacketType::MercuryEvent = cmd {
            // TODO: This is just a workaround to make utf-8 encoded usernames work.
            // A better solution would be to use an uri struct and urlencode it directly
            // before sending while saving the subscription under its unencoded form.
            let mut uri_split = response.uri.split('/');

            let encoded_uri = std::iter::once(uri_split.next().unwrap_or_default().to_string())
                .chain(uri_split.map(|component| {
                    form_urlencoded::byte_serialize(component.as_bytes()).collect::<String>()
                }))
                .collect::<Vec<String>>()
                .join("/");

            let mut found = false;

            self.lock(|inner| {
                inner.subscriptions.retain(|(prefix, sub)| {
                    if encoded_uri.starts_with(prefix) {
                        found = true;

                        // if send fails, remove from list of subs
                        // TODO: send unsub message
                        sub.send(response.clone()).is_ok()
                    } else {
                        // URI doesn't match
                        true
                    }
                });
            });

            if found {
                Ok(())
            } else if self.session().dealer().handles(&response.uri) {
                trace!("mercury response <{}> is handled by dealer", response.uri);
                Ok(())
            } else {
                debug!("unknown subscription uri={}", response.uri);
                trace!("response pushed over Mercury: {response:?}");
                Err(MercuryError::Response(response).into())
            }
        } else if let Some(cb) = pending.callback {
            cb.send(Ok(response)).map_err(|_| MercuryError::Channel)?;
            Ok(())
        } else {
            error!("can't handle Mercury response: {response:?}");
            Err(MercuryError::Response(response).into())
        }
    }

    pub(crate) fn shutdown(&self) {
        self.lock(|inner| {
            inner.invalid = true;
            // destroy the sending halves of the channels to signal everyone who is waiting for something.
            inner.pending.clear();
            inner.events.clear();
            inner.subscriptions.clear();
        });
    }
}

#[cfg(test)]
mod session_limits {
    use super::*;
    use crate::session::{Session, test_session};

    #[tokio::test]
    async fn request_lifetime_owns_pending_response() {
        let session = Session::new(Default::default(), None);
        assert!(session.mercury().get("hm://fixture").is_err());
        assert!(session.mercury().lock(|s| s.pending.is_empty()));

        let (session, mut rx) = test_session();
        let manager = session.mercury();
        for _ in 0..128 {
            let pending = manager.get("hm://fixture").unwrap();
            let (_, packet) = rx.recv().await.unwrap();
            let mut chunk = packet[..10].to_vec();
            chunk.extend_from_slice(&[2, 0, 1, 0, 2, 1, 2]);
            manager
                .dispatch(PacketType::MercuryReq, chunk.into())
                .unwrap();
            assert_eq!(manager.lock(|s| s.pending.len()), 1);
            drop(pending);
            assert!(manager.lock(|s| s.pending.is_empty()));
        }
        let pending = manager.get("hm://fixture").unwrap();
        session.shutdown();
        assert!(pending.await.is_err());
        assert!(manager.get("hm://fixture").is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_reply_cannot_keep_its_own_sender_alive() {
        let (session, _rx) = test_session();
        let manager = session.mercury().clone();
        let waiting = manager.get("hm://fixture").unwrap();
        drop(session);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), waiting)
                .await
                .expect("request outlived its session")
                .is_err()
        );
        assert!(manager.lock(|s| s.pending.is_empty()));
        assert!(manager.get("hm://fixture").is_err());
    }

    #[tokio::test]
    async fn multipart_reply_completes_and_releases_its_slot() {
        let (session, mut rx) = test_session();
        let manager = session.mercury();
        let waiting = manager.get("hm://fixture").unwrap();
        let (_, packet) = rx.recv().await.unwrap();
        let mut header = protocol::mercury::Header::new();
        header.set_uri("hm://fixture".into());
        header.set_status_code(200);
        let header = header.write_to_bytes().unwrap();
        let mut first = packet[..10].to_vec();
        first.extend_from_slice(&[2, 0, 2]);
        first.extend_from_slice(&(header.len() as u16).to_be_bytes());
        first.extend_from_slice(&header);
        first.extend_from_slice(&[0, 2, 1, 2]);
        manager
            .dispatch(PacketType::MercuryReq, first.into())
            .unwrap();
        let mut last = packet[..10].to_vec();
        last.extend_from_slice(&[1, 0, 1, 0, 2, 3, 4]);
        manager
            .dispatch(PacketType::MercuryReq, last.into())
            .unwrap();
        assert_eq!(waiting.await.unwrap().payload, vec![vec![1, 2, 3, 4]]);
        assert!(manager.lock(|s| s.pending.is_empty()));
    }

    #[tokio::test]
    async fn response_storage_is_bounded_even_after_the_writer_drains() {
        let (session, mut rx) = test_session();
        let manager = session.mercury();
        let mut waiting = Vec::new();
        for _ in 0..16 {
            waiting.push(manager.get("hm://fixture").unwrap());
            rx.recv().await.unwrap();
        }
        let mut part = vec![0, 8];
        part.extend_from_slice(&0u64.to_be_bytes());
        part.extend_from_slice(&[2, 0, 1, 0, 1, 1]);
        manager
            .dispatch(PacketType::MercuryReq, part.into())
            .unwrap();
        assert_eq!(manager.lock(|s| s.pending.len()), 16);
        assert!(manager.get("hm://fixture").is_err());
        assert!(rx.try_recv().is_err());
        drop(waiting);
        let waiting = manager.get("hm://fixture").unwrap();
        let (_, packet) = rx.recv().await.unwrap();
        let mut part = packet[..10].to_vec();
        part.extend_from_slice(&[2, 0, 1, 0x80, 0]);
        part.resize(part.len() + 32768, 0);
        for _ in 0..8 {
            manager
                .dispatch(PacketType::MercuryReq, part.clone().into())
                .unwrap();
        }
        assert!(
            manager
                .dispatch(PacketType::MercuryReq, part.into())
                .is_err()
        );
        assert!(waiting.await.is_err());
        assert!(manager.lock(|s| s.pending.is_empty()));
    }

    #[tokio::test]
    async fn incomplete_frames_and_empty_replies_are_errors() {
        let (session, mut rx) = test_session();
        let manager = session.mercury();
        for suffix in [&[1, 0, 0][..], &[1, 0, 1, 0, 4, 0], &[1, 0, 1, 0]] {
            let waiting = manager.get("hm://fixture").unwrap();
            let (_, packet) = rx.recv().await.unwrap();
            let mut fragment = packet[..10].to_vec();
            fragment.extend_from_slice(suffix);
            assert!(
                manager
                    .dispatch(PacketType::MercuryReq, fragment.into())
                    .is_err()
            );
            assert!(waiting.await.is_err());
        }
        for len in 0..5 {
            assert!(
                manager
                    .dispatch(PacketType::MercuryReq, vec![0; len].into())
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn partial_events_cannot_block_or_overwrite_solicited_replies() {
        let (session, mut rx) = test_session();
        let manager = session.mercury();
        let event = |seq: u64, suffix: &[u8]| {
            let mut data = vec![0, 8];
            data.extend_from_slice(&seq.to_be_bytes());
            data.extend_from_slice(suffix);
            manager.dispatch(PacketType::MercuryEvent, data.into())
        };
        for seq in 0..64 {
            let _ = event(seq, &[2, 0, 1, 0, 1, 7]);
        }
        assert_eq!(manager.lock(|s| s.events.len()), MAX_PARTIAL_EVENTS);
        let waiting = manager.get("hm://fixture").unwrap();
        rx.recv().await.unwrap();
        assert!(event(0, &[0, 0, 0]).is_err());
        assert!(event(1, &[7, 0, 1, 0, 1, 4]).is_err());
        assert_eq!(manager.lock(|s| s.pending.len()), 1);
        drop(waiting);
        assert!(manager.lock(|s| s.pending.is_empty()));
    }
}
