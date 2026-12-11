//! What this phone's GATT server holds for the connectors that read it:
//! one queue per connector identity — two addresses of one phone share
//! it — served chunk by chunk from a cursor.

use std::collections::{HashMap, VecDeque};

use crate::{FoundPeer, Reach};

use crate::frame::OutboxChunk;

/// A batch for a connector waits here whole — a file's block is ~55
/// messages — so the cap holds several files.
pub const OUTBOX_MAX_MESSAGES: usize = 1_024;

/// How long a connector counts as linked after it was last heard from
/// (its caller write, or a chunk served to it).
pub const LINKED_TTL_MS: i64 = 75_000;

pub use crate::CALLER_PEER_PREFIX;

/// A connector, by its identity in hex.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallerId(String);

impl CallerId {
    pub fn of(identity: &[u8]) -> Self {
        Self(identity.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    /// The connector a scan's peer id names; `None` for an address.
    pub fn from_peer_id(peer_id: &str) -> Option<Self> {
        let hex = peer_id.strip_prefix(CALLER_PEER_PREFIX)?;
        let valid = !hex.is_empty()
            && hex.len() % 2 == 0
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        valid.then(|| Self(hex.to_owned()))
    }

    pub fn peer_id(&self) -> String {
        format!("{CALLER_PEER_PREFIX}{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueError {
    /// Not heard from within [`LINKED_TTL_MS`]: an outbox nobody reads
    /// delivers nothing.
    Unreachable,
    /// Longer than a chunk offset (u16) can address.
    TooLarge,
}

#[derive(Debug)]
struct Outbox {
    identity: Vec<u8>,
    heard_ms: i64,
    messages: VecDeque<Vec<u8>>,
    /// Where the next chunk of the front message starts.
    cursor: usize,
}

/// One served chunk, and what an unconfirmed push of it puts back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    caller: CallerId,
    chunk: OutboxChunk,
    /// The message the chunk ended — it left the queue with it.
    finished: Option<Vec<u8>>,
}

impl Served {
    pub fn chunk(&self) -> &OutboxChunk {
        &self.chunk
    }

    pub fn is_empty(&self) -> bool {
        matches!(self.chunk, OutboxChunk::Empty)
    }
}

#[derive(Debug, Default)]
pub struct Outboxes {
    by_caller: HashMap<CallerId, Outbox>,
}

impl Outboxes {
    /// A connector named itself (its caller write): linked from now on,
    /// and the message a collection left half read starts over — every
    /// collection begins at a message start.
    pub fn heard(&mut self, identity: &[u8], now_ms: i64) -> CallerId {
        let caller = CallerId::of(identity);
        let outbox = self
            .by_caller
            .entry(caller.clone())
            .or_insert_with(|| Outbox {
                identity: identity.to_vec(),
                heard_ms: now_ms,
                messages: VecDeque::new(),
                cursor: 0,
            });
        outbox.heard_ms = now_ms;
        outbox.cursor = 0;
        caller
    }

    /// Leaves `payload` for `caller`; past the cap the oldest goes.
    pub fn queue(
        &mut self,
        caller: &CallerId,
        payload: Vec<u8>,
        now_ms: i64,
    ) -> Result<(), QueueError> {
        if payload.len() > usize::from(u16::MAX) {
            return Err(QueueError::TooLarge);
        }
        let Some(outbox) = self
            .by_caller
            .get_mut(caller)
            .filter(|outbox| now_ms - outbox.heard_ms < LINKED_TTL_MS)
        else {
            return Err(QueueError::Unreachable);
        };
        if outbox.messages.len() >= OUTBOX_MAX_MESSAGES {
            outbox.messages.pop_front();
            outbox.cursor = 0;
        }
        outbox.messages.push_back(payload);
        Ok(())
    }

    /// The next chunk for `caller`, at most `room` bytes of its message;
    /// the LAST one dequeues it. Serving counts as hearing from it.
    pub fn serve(&mut self, caller: &CallerId, room: usize, now_ms: i64) -> Served {
        let empty = Served {
            caller: caller.clone(),
            chunk: OutboxChunk::Empty,
            finished: None,
        };
        let Some(outbox) = self.by_caller.get_mut(caller) else {
            return empty;
        };
        outbox.heard_ms = now_ms;
        let Some(message) = outbox.messages.front() else {
            return empty;
        };
        let from = outbox.cursor.min(message.len());
        let to = message.len().min(from + room);
        let bytes = message
            .get(from..to)
            .map(<[u8]>::to_vec)
            .unwrap_or_default();
        // `queue` keeps every message within a u16 offset.
        let offset = u16::try_from(from).unwrap_or(u16::MAX);
        let last = to == message.len();
        let finished = if last {
            outbox.cursor = 0;
            outbox.messages.pop_front()
        } else {
            outbox.cursor = to;
            None
        };
        Served {
            caller: caller.clone(),
            chunk: OutboxChunk::Part {
                last,
                offset,
                bytes,
            },
            finished,
        }
    }

    /// A pushed chunk went unconfirmed: its message goes back to the
    /// front, sent from its start by the next push or collection.
    pub fn unconfirmed(&mut self, served: Served) {
        let Some(outbox) = self.by_caller.get_mut(&served.caller) else {
            return;
        };
        if let Some(message) = served.finished {
            outbox.messages.push_front(message);
        }
        outbox.cursor = 0;
    }

    pub fn has_waiting(&self, caller: &CallerId) -> bool {
        self.by_caller
            .get(caller)
            .is_some_and(|outbox| !outbox.messages.is_empty())
    }

    /// The connectors heard from within [`LINKED_TTL_MS`] — peers of a
    /// scan like any other, reachable through their outbox only.
    pub fn linked(&self, now_ms: i64) -> Vec<FoundPeer> {
        let mut peers: Vec<FoundPeer> = self
            .by_caller
            .iter()
            .filter(|(_, outbox)| now_ms - outbox.heard_ms < LINKED_TTL_MS)
            .map(|(caller, outbox)| caller_peer(caller, &outbox.identity))
            .collect();
        peers.sort_by(|a, b| a.address.cmp(&b.address));
        peers
    }

    pub fn clear(&mut self) {
        self.by_caller.clear();
    }
}

/// A connector as a scan reports it.
pub fn caller_peer(caller: &CallerId, identity: &[u8]) -> FoundPeer {
    FoundPeer {
        address: caller.peer_id(),
        rssi: 0,
        identity: identity.to_vec(),
        reach: Reach::Caller,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &[u8] = &[0xab, 0x01];

    fn part(last: bool, offset: u16, bytes: &[u8]) -> OutboxChunk {
        OutboxChunk::Part {
            last,
            offset,
            bytes: bytes.to_vec(),
        }
    }

    fn linked(now_ms: i64) -> (Outboxes, CallerId) {
        let mut outboxes = Outboxes::default();
        let caller = outboxes.heard(ID, now_ms);
        (outboxes, caller)
    }

    #[test]
    fn a_caller_is_named_by_its_identity_in_hex() {
        let caller = CallerId::of(ID);
        assert_eq!(caller.peer_id(), "c:ab01");
        assert_eq!(CallerId::from_peer_id("c:ab01"), Some(caller));
        assert_eq!(CallerId::from_peer_id("AA:BB:CC"), None);
        assert_eq!(CallerId::from_peer_id("c:abc"), None);
        assert_eq!(CallerId::from_peer_id("c:"), None);
    }

    // A long message is served MORE…LAST at offsets 0, room, 2·room, then
    // EMPTY.
    #[test]
    fn a_long_message_is_served_in_chunks_then_empty() {
        let (mut outboxes, caller) = linked(0);
        let message: Vec<u8> = (0..20).collect();
        outboxes.queue(&caller, message.clone(), 0).expect("queued");
        let chunks: Vec<OutboxChunk> = (0..4)
            .map(|_| outboxes.serve(&caller, 8, 0).chunk)
            .collect();
        assert_eq!(
            chunks,
            vec![
                part(false, 0, &message[0..8]),
                part(false, 8, &message[8..16]),
                part(true, 16, &message[16..20]),
                OutboxChunk::Empty,
            ]
        );
    }

    // An unconfirmed LAST re-queues its message in front of the rest.
    #[test]
    fn an_unconfirmed_last_re_queues_the_message_in_front() {
        let (mut outboxes, caller) = linked(0);
        outboxes.queue(&caller, b"one".to_vec(), 0).expect("queued");
        outboxes.queue(&caller, b"two".to_vec(), 0).expect("queued");
        let served = outboxes.serve(&caller, 8, 0);
        assert_eq!(served.chunk, part(true, 0, b"one"));
        outboxes.unconfirmed(served);
        assert_eq!(outboxes.serve(&caller, 8, 0).chunk, part(true, 0, b"one"));
        assert_eq!(outboxes.serve(&caller, 8, 0).chunk, part(true, 0, b"two"));
    }

    // An unconfirmed MORE resets the cursor: the message starts over.
    #[test]
    fn an_unconfirmed_more_resets_the_cursor() {
        let (mut outboxes, caller) = linked(0);
        outboxes
            .queue(&caller, b"abcdefghijkl".to_vec(), 0)
            .expect("queued");
        let served = outboxes.serve(&caller, 8, 0);
        assert_eq!(served.chunk, part(false, 0, b"abcdefgh"));
        outboxes.unconfirmed(served);
        assert_eq!(
            outboxes.serve(&caller, 8, 0).chunk,
            part(false, 0, b"abcdefgh")
        );
        assert_eq!(outboxes.serve(&caller, 8, 0).chunk, part(true, 8, b"ijkl"));
    }

    // A caller write (`heard`) rewinds the message a collection left half
    // read.
    #[test]
    fn hearing_the_caller_again_rewinds_a_half_served_message() {
        let (mut outboxes, caller) = linked(0);
        outboxes
            .queue(&caller, b"abcdefghijkl".to_vec(), 0)
            .expect("queued");
        outboxes.serve(&caller, 8, 0);
        outboxes.heard(ID, 1);
        assert_eq!(
            outboxes.serve(&caller, 8, 1).chunk,
            part(false, 0, b"abcdefgh")
        );
    }

    // TTL: a connector not heard from for 75 s is unreachable; a served
    // chunk counts as hearing from it.
    #[test]
    fn ttl_expiry_is_unreachable_and_a_served_chunk_refreshes_it() {
        let (mut outboxes, caller) = linked(0);
        assert_eq!(outboxes.queue(&caller, vec![1], LINKED_TTL_MS - 1), Ok(()));
        assert_eq!(
            outboxes.queue(&caller, vec![2], LINKED_TTL_MS),
            Err(QueueError::Unreachable)
        );
        outboxes.serve(&caller, 8, 60_000);
        assert_eq!(
            outboxes.queue(&caller, vec![3], 60_000 + LINKED_TTL_MS - 1),
            Ok(())
        );
        assert!(outboxes.linked(60_000 + LINKED_TTL_MS - 1).len() == 1);
        assert!(outboxes.linked(60_000 + LINKED_TTL_MS).is_empty());
        assert_eq!(
            outboxes.queue(&CallerId::of(&[9]), vec![1], 0),
            Err(QueueError::Unreachable)
        );
    }

    // The cap drops the oldest message and restarts the front one.
    #[test]
    fn the_cap_drops_the_oldest() {
        let (mut outboxes, caller) = linked(0);
        (0..OUTBOX_MAX_MESSAGES).for_each(|i| {
            let index = u16::try_from(i).expect("small");
            outboxes
                .queue(&caller, index.to_be_bytes().to_vec(), 0)
                .expect("queued");
        });
        outboxes.queue(&caller, b"new".to_vec(), 0).expect("queued");
        assert_eq!(outboxes.serve(&caller, 8, 0).chunk, part(true, 0, &[0, 1]));
    }

    #[test]
    fn a_message_beyond_a_u16_offset_is_refused() {
        let (mut outboxes, caller) = linked(0);
        assert_eq!(
            outboxes.queue(&caller, vec![0; usize::from(u16::MAX) + 1], 0),
            Err(QueueError::TooLarge)
        );
    }

    // The linked connectors come back as scan peers, once per identity.
    #[test]
    fn linked_connectors_are_caller_peers() {
        let (mut outboxes, _) = linked(0);
        outboxes.heard(ID, 5);
        assert_eq!(
            outboxes.linked(5),
            vec![FoundPeer {
                address: "c:ab01".into(),
                rssi: 0,
                identity: ID.to_vec(),
                reach: Reach::Caller,
            }]
        );
    }
}
