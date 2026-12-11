//! This phone's GATT server, per central link: its MTU, who it said it
//! is, its outbox subscription, whether it collects or a push runs, and
//! its writes being reassembled. Every platform callback is one call
//! here; what it caused comes back as values — platform events to report, links
//! to push to, the bytes to answer — and the caller acts on them after
//! it let go of this state.
//!
//! A connector is linked to us while one of its links is subscribed for
//! indications AND named by its caller write — whichever came second —
//! and reported so ([`NearbyLink`] with its connector id, `c:<hex>`), like
//! the links we keep: the domain sends it nothing over a link of its own
//! while it stands (device round 54: the iPhone's own connect to a phone
//! linked to it hung until a relaunch). A caller write of [`BYE`] ends
//! that: the connector's keeper closes the link right after it.
//!
//! A frame written to the inbox names the connector the writer's caller
//! write named on that link ([`crate::NearbyFrame::reply_to`]): a reply
//! goes into its outbox.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::BYE;
use crate::FoundPeer;
use crate::nearby_gatt::WriteKind;
use crate::{NearbyEvent, NearbyFrame, NearbyLink};
use amboss_ble::{LinkId, PushResult, Subscription};

use crate::frame::{DEFAULT_MTU, Dropped, FragmentJoiner, OutboxChunk, chunk_room};
use crate::outbox::{CallerId, Outboxes, QueueError, Served, caller_peer};

/// A push to one central: one run at a time, one chunk in flight.
#[derive(Debug, Default)]
enum Push {
    #[default]
    Idle,
    Running,
    /// Sent, waiting for the central's confirmation.
    InFlight(Served),
}

#[derive(Debug)]
struct Central {
    mtu: u16,
    /// Who its caller write said it is.
    caller: Option<CallerId>,
    subscription: Subscription,
    /// From a caller write while not subscribed for indications (or a
    /// read that took a chunk) until it read the outbox empty: nothing is
    /// pushed meanwhile — a push and its reads drained one queue at once,
    /// and the reader dropped every chunk that did not continue the one it
    /// held (device 2026-10-07). A central that takes pushes never
    /// collects: its reads are EMPTY, the push carries the queue.
    collecting: bool,
    push: Push,
    fragments: FragmentJoiner,
    /// Long (prepared) writes, per characteristic, until executed.
    prepared: BTreeMap<WriteKind, Vec<u8>>,
}

impl Default for Central {
    fn default() -> Self {
        Self {
            mtu: DEFAULT_MTU,
            caller: None,
            subscription: Subscription::Off,
            collecting: false,
            push: Push::Idle,
            fragments: FragmentJoiner::default(),
            prepared: BTreeMap::new(),
        }
    }
}

impl Central {
    /// Pushed to only when subscribed for indications on THIS link: a
    /// notification reports success at local queueing, so a central that
    /// reconnected without subscribing again lost every message pushed to
    /// it (device round 48).
    fn takes_pushes(&self) -> bool {
        self.subscription == Subscription::Indicate && !self.collecting && self.caller.is_some()
    }
}

#[derive(Debug, Default)]
pub struct Server {
    centrals: HashMap<LinkId, Central>,
    outboxes: Outboxes,
    /// Links a step made due for a push — a caller write, a subscription
    /// or a read of a central that takes pushes, something waiting for
    /// it; taken by [`Self::take_due_pushes`] and kicked outside the lock.
    due: Vec<LinkId>,
}

impl Server {
    /// The connector a link of the same handle left is no longer linked.
    pub fn connected(&mut self, link: LinkId) -> Vec<NearbyEvent> {
        let unlinked = self.disconnected(link);
        self.centrals.insert(link, Central::default());
        unlinked
    }

    /// Forgets the link — its MTU, subscription and half writes; a chunk
    /// in flight counts as unconfirmed. Its connector, linked on no other
    /// link, is no longer linked.
    pub fn disconnected(&mut self, link: LinkId) -> Vec<NearbyEvent> {
        let ((), unlinked) = self.linking(|server| {
            if let Some(central) = server.centrals.remove(&link) {
                if let Some(half) = central.fragments.half() {
                    log::info!(target: crate::LOG_TARGET,
                        "server: link {} half payload {half} B lost with the link",
                        link.0
                    );
                }
                server.settle_lost(central);
            }
        });
        unlinked
    }

    pub fn mtu(&mut self, link: LinkId, mtu: u16) {
        self.central(link).mtu = mtu;
    }

    /// A named connector subscribing for indications is linked, one
    /// unsubscribing no longer; subscribed and named, what waits for it is
    /// pushed now ([`Self::take_due_pushes`]).
    pub fn subscribe(&mut self, link: LinkId, subscription: Subscription) -> Vec<NearbyEvent> {
        let ((), links) = self.linking(|server| server.central(link).subscription = subscription);
        self.push_if_waiting(link);
        links
    }

    /// The links a step made due for a push (decided 2026-10-16, device
    /// round 59: a frame for a standing link is pushed the moment it is
    /// queued — the joiner's collection read the hotspot offer chunk by
    /// chunk while the server held the push back).
    pub fn take_due_pushes(&mut self) -> Vec<LinkId> {
        let mut due = std::mem::take(&mut self.due);
        due.sort_unstable();
        due.dedup();
        due
    }

    pub fn write(
        &mut self,
        link: LinkId,
        kind: WriteKind,
        value: &[u8],
        now_ms: i64,
    ) -> Vec<NearbyEvent> {
        match kind {
            WriteKind::Inbox => {
                let central = self.central(link);
                let reply_to = central.caller.as_ref().map(CallerId::peer_id);
                let fragments = &mut central.fragments;
                match fragments.drops(value) {
                    Some(Dropped::NoPayloadOpen(bytes)) => log::info!(target: crate::LOG_TARGET,
                        "server: link {} dropped {bytes} B: no payload open",
                        link.0
                    ),
                    Some(Dropped::FlushOverHalf(half)) => log::info!(target: crate::LOG_TARGET,
                        "server: link {} FLUSH over a half payload ({half} B): its rest was lost",
                        link.0
                    ),
                    Some(Dropped::FirstOverHalf(half)) => log::info!(target: crate::LOG_TARGET,
                        "server: link {} half payload {half} B dropped by a new FIRST",
                        link.0
                    ),
                    None => {}
                }
                fragments
                    .take(value)
                    .map(|bytes| NearbyEvent::Frame(NearbyFrame { bytes, reply_to }))
                    .into_iter()
                    .collect()
            }
            WriteKind::Caller => self.caller_write(link, value, now_ms),
        }
    }

    /// One long-write chunk; one at offset 0 starts a new long write —
    /// what an earlier one left (its link dropped before the execute) is
    /// not glued in front of it.
    pub fn prepare(&mut self, link: LinkId, kind: WriteKind, offset: u16, value: &[u8]) {
        let prepared = &mut self.central(link).prepared;
        if offset == 0 {
            prepared.remove(&kind);
        }
        prepared.entry(kind).or_default().extend_from_slice(value);
    }

    /// Commits the link's long writes, or discards them.
    pub fn execute(&mut self, link: LinkId, commit: bool, now_ms: i64) -> Vec<NearbyEvent> {
        let prepared = std::mem::take(&mut self.central(link).prepared);
        if !commit {
            return Vec::new();
        }
        prepared
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .flat_map(|(kind, value)| self.write(link, kind, &value, now_ms))
            .collect()
    }

    /// The next outbox chunk for a read, encoded. Every read takes the
    /// next chunk; the EMPTY one ends the collection. A central that takes
    /// pushes reads EMPTY at once: the push carries its queue (one path
    /// per queue), and a push is due if something waits.
    pub fn read_outbox(&mut self, link: LinkId, now_ms: i64) -> Vec<u8> {
        if self.centrals.get(&link).is_some_and(Central::takes_pushes) {
            self.push_if_waiting(link);
            return OutboxChunk::Empty.encode();
        }
        let central = self.centrals.entry(link).or_default();
        let Some(caller) = central.caller.as_ref() else {
            return OutboxChunk::Empty.encode();
        };
        let served = self.outboxes.serve(caller, chunk_room(central.mtu), now_ms);
        central.collecting = !served.is_empty();
        served.chunk().encode()
    }

    /// The next chunk of `link`'s push, encoded; `None` ends the run —
    /// nothing runs, the central stopped taking pushes, or a chunk is
    /// still in flight.
    pub fn push_next(&mut self, link: LinkId, now_ms: i64) -> Option<Vec<u8>> {
        let central = self.centrals.get_mut(&link)?;
        if !matches!(central.push, Push::Running) {
            return None;
        }
        let (true, Some(caller)) = (central.takes_pushes(), central.caller.as_ref()) else {
            central.push = Push::Idle;
            return None;
        };
        let served = self.outboxes.serve(caller, chunk_room(central.mtu), now_ms);
        let chunk = served.chunk().encode();
        central.push = Push::InFlight(served);
        Some(chunk)
    }

    /// The chunk in flight settled. Confirmed, the run goes on — past its
    /// EMPTY only when something was queued meanwhile; unconfirmed, its
    /// message waits for the next push or collection.
    pub fn push_done(&mut self, link: LinkId, result: PushResult) {
        let Some(central) = self.centrals.get_mut(&link) else {
            return;
        };
        let Push::InFlight(served) = std::mem::take(&mut central.push) else {
            return;
        };
        match result {
            PushResult::Confirmed | PushResult::Queued => {
                let more = !served.is_empty()
                    || central
                        .caller
                        .as_ref()
                        .is_some_and(|caller| self.outboxes.has_waiting(caller));
                if more && central.takes_pushes() {
                    central.push = Push::Running;
                }
            }
            PushResult::Unconfirmed => self.outboxes.unconfirmed(served),
        }
    }

    /// Leaves `payload` for `caller`; the links to kick a push on — each
    /// subscribed for indications, not collecting, no push running.
    pub fn queue(
        &mut self,
        caller: &CallerId,
        payload: Vec<u8>,
        now_ms: i64,
    ) -> Result<Vec<LinkId>, QueueError> {
        self.outboxes.queue(caller, payload, now_ms)?;
        let mut kicks: Vec<LinkId> = self
            .centrals
            .iter_mut()
            .filter(|(_, central)| {
                central.caller.as_ref() == Some(caller)
                    && central.takes_pushes()
                    && matches!(central.push, Push::Idle)
            })
            .map(|(link, central)| {
                central.push = Push::Running;
                *link
            })
            .collect();
        kicks.sort_unstable();
        Ok(kicks)
    }

    /// The connectors linked to us, as a scan reports them.
    pub fn callers(&self, now_ms: i64) -> Vec<FoundPeer> {
        self.outboxes.linked(now_ms)
    }

    /// Bluetooth went down: every link is gone, what waits for the
    /// connectors stays. No connector is linked any more.
    pub fn reset(&mut self) -> Vec<NearbyEvent> {
        let ((), unlinked) = self.linking(|server| {
            let centrals: Vec<Central> = server
                .centrals
                .drain()
                .map(|(_, central)| central)
                .collect();
            centrals
                .into_iter()
                .for_each(|central| server.settle_lost(central));
        });
        unlinked
    }

    /// The server closed: nothing waits any more, nobody is linked.
    pub fn close(&mut self) -> Vec<NearbyEvent> {
        let ((), unlinked) = self.linking(|server| {
            server.centrals.clear();
            server.outboxes.clear();
        });
        unlinked
    }

    fn central(&mut self, link: LinkId) -> &mut Central {
        self.centrals.entry(link).or_default()
    }

    /// A push starts on `link` when its central takes pushes, none runs,
    /// and something waits for it.
    fn push_if_waiting(&mut self, link: LinkId) {
        let Some(central) = self.centrals.get_mut(&link) else {
            return;
        };
        let waiting = central
            .caller
            .as_ref()
            .is_some_and(|caller| self.outboxes.has_waiting(caller));
        if waiting && central.takes_pushes() && matches!(central.push, Push::Idle) {
            central.push = Push::Running;
            self.due.push(link);
        }
    }

    /// The connectors linked to us: named, and subscribed for indications,
    /// on one of their links at least.
    fn linked_connectors(&self) -> BTreeSet<CallerId> {
        self.centrals
            .values()
            .filter(|central| central.subscription == Subscription::Indicate)
            .filter_map(|central| central.caller.clone())
            .collect()
    }

    /// Runs `step`; the connectors it linked, then those it unlinked, as
    /// link events.
    fn linking<T>(&mut self, step: impl FnOnce(&mut Self) -> T) -> (T, Vec<NearbyEvent>) {
        let before = self.linked_connectors();
        let stepped = step(self);
        let after = self.linked_connectors();
        let event = |caller: &CallerId, subscribed: bool| {
            NearbyEvent::Link(NearbyLink {
                address: caller.peer_id(),
                subscribed,
            })
        };
        let links = after
            .difference(&before)
            .map(|caller| event(caller, true))
            .chain(before.difference(&after).map(|caller| event(caller, false)))
            .collect();
        (stepped, links)
    }

    /// The connector on `link` said goodbye ([`BYE`]): its link closes now.
    /// Linked on no other link, it is no longer linked; what waits for it
    /// stays queued for its next link.
    fn goodbye(&mut self, link: LinkId) -> Vec<NearbyEvent> {
        log::info!(target: crate::LOG_TARGET, "server: link {} bye", link.0);
        let ((), unlinked) = self.linking(|server| {
            if let Some(central) = server.centrals.get_mut(&link) {
                central.caller = None;
                central.collecting = false;
                if matches!(central.push, Push::Running) {
                    central.push = Push::Idle;
                }
            }
        });
        unlinked
    }

    fn settle_lost(&mut self, central: Central) {
        if let Push::InFlight(served) = central.push {
            self.outboxes.unconfirmed(served);
        }
    }

    /// A connector said who it is: what waits for it starts at a message
    /// start — pushed now when it is subscribed for indications, else
    /// collected by its reads — and a peer new on this link is reported
    /// at once instead of at the next scan (device 2026-10-10: 2–4 s) —
    /// then, subscribed on it already, its link.
    fn caller_write(&mut self, link: LinkId, identity: &[u8], now_ms: i64) -> Vec<NearbyEvent> {
        if identity.is_empty() {
            return Vec::new();
        }
        if identity == BYE {
            return self.goodbye(link);
        }
        let (event, links) = self.linking(|server| {
            let caller = server.outboxes.heard(identity, now_ms);
            let central = server.centrals.entry(link).or_default();
            let fresh = central.caller.as_ref() != Some(&caller);
            central.collecting = central.subscription != Subscription::Indicate;
            if matches!(central.push, Push::Running) {
                central.push = Push::Idle;
            }
            let event = fresh.then(|| NearbyEvent::Caller(caller_peer(&caller, identity)));
            central.caller = Some(caller);
            event
        });
        self.push_if_waiting(link);
        event.into_iter().chain(links).collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::Reach;

    use super::*;
    use crate::frame::{FLUSH, FRAGMENT_FIRST, FRAGMENT_LAST, fragments};

    const A: LinkId = LinkId(1);
    const B: LinkId = LinkId(2);
    const ID: &[u8] = &[0xab, 0x01];

    fn caller() -> CallerId {
        CallerId::of(ID)
    }

    fn decode(value: &[u8]) -> OutboxChunk {
        OutboxChunk::decode(value).expect("a chunk")
    }

    fn part(last: bool, offset: u16, bytes: &[u8]) -> OutboxChunk {
        OutboxChunk::Part {
            last,
            offset,
            bytes: bytes.to_vec(),
        }
    }

    /// A central on `link` that named itself and read its outbox empty.
    fn linked(server: &mut Server, link: LinkId, subscription: Subscription) {
        server.connected(link);
        server.subscribe(link, subscription);
        server.write(link, WriteKind::Caller, ID, 0);
        while decode(&server.read_outbox(link, 0)) != OutboxChunk::Empty {}
    }

    /// A frame written by a central that named nobody.
    fn unnamed(bytes: Vec<u8>) -> NearbyEvent {
        NearbyEvent::Frame(NearbyFrame {
            bytes,
            reply_to: None,
        })
    }

    fn drain_push(server: &mut Server, link: LinkId) -> Vec<OutboxChunk> {
        std::iter::from_fn(|| {
            let chunk = server.push_next(link, 0)?;
            server.push_done(link, PushResult::Confirmed);
            Some(decode(&chunk))
        })
        .collect()
    }

    // A long message is read MORE…LAST at offsets 0, room, 2·room, then
    // EMPTY — room from the link's MTU (23 → 16).
    #[test]
    fn a_long_message_is_read_in_chunks_of_the_links_room() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Off);
        let message: Vec<u8> = (0..40).collect();
        server.queue(&caller(), message.clone(), 0).expect("queued");
        let read: Vec<OutboxChunk> = (0..4).map(|_| decode(&server.read_outbox(A, 0))).collect();
        assert_eq!(
            read,
            vec![
                part(false, 0, &message[..16]),
                part(false, 16, &message[16..32]),
                part(true, 32, &message[32..]),
                OutboxChunk::Empty,
            ]
        );
    }

    // A central at MTU 517 (an Android one): every read and push is at
    // most 512 bytes, GATT's attribute limit — the message in chunks of
    // 509 at offsets 0 and 509.
    #[test]
    fn a_link_at_mtu_517_reads_and_pushes_at_most_512_bytes() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        server.mtu(A, 517);
        let message: Vec<u8> = (0..1_000u16).map(|i| i.to_le_bytes()[0]).collect();
        server.queue(&caller(), message.clone(), 0).expect("queued");
        let first = server.push_next(A, 0).expect("a push");
        assert_eq!(first.len(), 512);
        assert_eq!(decode(&first), part(false, 0, &message[..509]));
        server.push_done(A, PushResult::Unconfirmed);
        server.write(A, WriteKind::Caller, ID, 0);
        assert_eq!(server.take_due_pushes(), vec![A]);
        let again = server.push_next(A, 0).expect("pushed again");
        assert_eq!(again.len(), 512);
        server.push_done(A, PushResult::Confirmed);
        assert_eq!(
            server.push_next(A, 0).map(|c| decode(&c)),
            Some(part(true, 509, &message[509..]))
        );
        let mut reader = Server::default();
        linked(&mut reader, A, Subscription::Off);
        reader.mtu(A, 517);
        reader.queue(&caller(), message, 0).expect("queued");
        assert_eq!(
            reader.read_outbox(A, 0).len(),
            512,
            "a read at most 512 too"
        );
    }

    // A caller write rewinds a half-served message: the next collection
    // starts at its start.
    #[test]
    fn a_caller_write_rewinds_a_half_served_message() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Off);
        server
            .queue(&caller(), (0..40).collect(), 0)
            .expect("queued");
        assert_eq!(
            decode(&server.read_outbox(A, 0)),
            part(false, 0, &(0..16).collect::<Vec<u8>>())
        );
        server.write(A, WriteKind::Caller, ID, 1);
        assert!(matches!(
            decode(&server.read_outbox(A, 1)),
            OutboxChunk::Part { offset: 0, .. }
        ));
    }

    // A read from a central that never named itself is EMPTY.
    #[test]
    fn a_read_before_the_caller_write_is_empty() {
        let mut server = Server::default();
        server.connected(A);
        assert_eq!(decode(&server.read_outbox(A, 0)), OutboxChunk::Empty);
    }

    // No push while the central collects — one that named itself before
    // it subscribed: queued during its collection, its reads take it; once
    // it read EMPTY, a queue kicks a push.
    #[test]
    fn no_push_while_the_central_collects() {
        let mut server = Server::default();
        server.connected(A);
        server.write(A, WriteKind::Caller, ID, 0);
        server.subscribe(A, Subscription::Indicate);
        assert_eq!(server.queue(&caller(), b"one".to_vec(), 0), Ok(vec![]));
        assert!(server.take_due_pushes().is_empty());
        assert_eq!(decode(&server.read_outbox(A, 0)), part(true, 0, b"one"));
        assert_eq!(decode(&server.read_outbox(A, 0)), OutboxChunk::Empty);
        assert_eq!(server.queue(&caller(), b"two".to_vec(), 0), Ok(vec![A]));
    }

    // Scenario (decided 2026-10-16, device round 59, I3): the host queued
    // the hotspot offer for the iPhone; its push went unconfirmed as the
    // hotspot came up and the link dropped. The iPhone reconnects:
    // subscribes for indications, says who it is — the offer is pushed at
    // once, not read chunk by chunk behind the frames queued after it
    // (2 s); its read is EMPTY, so its collection ends and the pushed frames
    // land as they come. A frame queued while that link stands is pushed
    // the moment it is queued.
    #[test]
    fn a_frame_for_a_standing_link_is_pushed_at_once() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        assert_eq!(server.queue(&caller(), b"offer".to_vec(), 0), Ok(vec![A]));
        server.push_next(A, 0);
        server.push_done(A, PushResult::Unconfirmed);
        server.disconnected(A);
        server
            .queue(&caller(), b"after".to_vec(), 0)
            .expect("queued");

        server.connected(B);
        server.subscribe(B, Subscription::Indicate);
        assert!(server.take_due_pushes().is_empty(), "not named yet");
        server.write(B, WriteKind::Caller, ID, 1);
        assert_eq!(
            server.take_due_pushes(),
            vec![B],
            "pushed at the caller write"
        );
        assert_eq!(
            decode(&server.read_outbox(B, 1)),
            OutboxChunk::Empty,
            "its read ends the collection: the push carries the queue"
        );
        assert_eq!(
            drain_push(&mut server, B),
            vec![
                part(true, 0, b"offer"),
                part(true, 0, b"after"),
                OutboxChunk::Empty
            ]
        );
        assert_eq!(server.queue(&caller(), b"next".to_vec(), 2), Ok(vec![B]));
    }

    // A push only to a central subscribed with indications on this link
    // (round 48): a notify subscriber and a central that reconnected
    // without subscribing again get nothing pushed — their messages wait
    // for their reads.
    #[test]
    fn a_push_only_to_a_central_subscribed_for_indications_on_this_link() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Notify);
        assert_eq!(server.queue(&caller(), b"one".to_vec(), 0), Ok(vec![]));
        server.disconnected(A);
        linked(&mut server, A, Subscription::Indicate);
        server.disconnected(A);
        server.connected(A);
        server.write(A, WriteKind::Caller, ID, 0);
        server.read_outbox(A, 0);
        assert_eq!(server.queue(&caller(), b"two".to_vec(), 0), Ok(vec![]));
        assert_eq!(decode(&server.read_outbox(A, 0)), part(true, 0, b"two"));
    }

    // One push run per central (D8): the run takes everything queued and
    // ends with EMPTY; a queue during the run kicks nothing more.
    #[test]
    fn one_push_run_takes_the_queue_and_ends_with_empty() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        assert_eq!(server.queue(&caller(), b"one".to_vec(), 0), Ok(vec![A]));
        assert_eq!(server.queue(&caller(), b"two".to_vec(), 0), Ok(vec![]));
        assert_eq!(
            drain_push(&mut server, A),
            vec![
                part(true, 0, b"one"),
                part(true, 0, b"two"),
                OutboxChunk::Empty
            ]
        );
        assert_eq!(server.push_next(A, 0), None);
    }

    // Something queued while the EMPTY was in flight: the run goes on
    // instead of leaving it for the next collection.
    #[test]
    fn a_message_queued_behind_the_empty_continues_the_run() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        server.queue(&caller(), b"one".to_vec(), 0).expect("queued");
        server.push_next(A, 0);
        server.push_done(A, PushResult::Confirmed);
        assert_eq!(
            server.push_next(A, 0).map(|c| decode(&c)),
            Some(OutboxChunk::Empty)
        );
        assert_eq!(server.queue(&caller(), b"two".to_vec(), 0), Ok(vec![]));
        server.push_done(A, PushResult::Queued);
        assert_eq!(
            drain_push(&mut server, A),
            vec![part(true, 0, b"two"), OutboxChunk::Empty]
        );
    }

    // No second chunk before the first settled (D9: a late confirmation
    // never confirms the next chunk).
    #[test]
    fn no_second_chunk_while_one_is_in_flight() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        server.queue(&caller(), b"one".to_vec(), 0).expect("queued");
        assert!(server.push_next(A, 0).is_some());
        assert_eq!(server.push_next(A, 0), None);
    }

    // An unconfirmed pushed LAST re-queues its message in front: the next
    // read starts it over.
    #[test]
    fn an_unconfirmed_push_leaves_the_message_queued() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        server.queue(&caller(), b"one".to_vec(), 0).expect("queued");
        server.push_next(A, 0);
        server.push_done(A, PushResult::Unconfirmed);
        assert_eq!(server.push_next(A, 0), None);
        assert_eq!(decode(&server.read_outbox(A, 0)), OutboxChunk::Empty);
        assert_eq!(server.take_due_pushes(), vec![A], "a read starts it again");
        assert_eq!(
            drain_push(&mut server, A),
            vec![part(true, 0, b"one"), OutboxChunk::Empty]
        );
    }

    // A disconnect with a chunk in flight leaves its message queued, and
    // forgets the link's MTU: a new link reads in default-MTU chunks.
    #[test]
    fn a_disconnect_forgets_the_mtu_and_keeps_an_in_flight_message() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        server.mtu(A, 185);
        let message: Vec<u8> = (0..40).collect();
        server.queue(&caller(), message.clone(), 0).expect("queued");
        assert_eq!(
            server.push_next(A, 0).map(|c| decode(&c)),
            Some(part(true, 0, &message))
        );
        server.disconnected(A);
        server.push_done(A, PushResult::Confirmed);
        server.connected(A);
        server.write(A, WriteKind::Caller, ID, 0);
        assert_eq!(
            decode(&server.read_outbox(A, 0)),
            part(false, 0, &message[..16])
        );
    }

    // Two addresses of one identity share one queue: what one link read
    // is gone for the other.
    #[test]
    fn two_links_of_one_identity_share_one_queue() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Off);
        linked(&mut server, B, Subscription::Off);
        server.queue(&caller(), b"one".to_vec(), 0).expect("queued");
        assert_eq!(decode(&server.read_outbox(B, 0)), part(true, 0, b"one"));
        assert_eq!(decode(&server.read_outbox(A, 0)), OutboxChunk::Empty);
        assert_eq!(server.callers(0).len(), 1);
    }

    // Reassembly: centrals are isolated — interleaved fragments of two
    // links make two frames.
    #[test]
    fn reassembly_keeps_centrals_apart() {
        let mut server = Server::default();
        let a: Vec<u8> = (0..30).collect();
        let b: Vec<u8> = (100..130).collect();
        let (fa, fb) = (fragments(&a, 20), fragments(&b, 20));
        let mut events = Vec::new();
        for (x, y) in fa.iter().zip(fb.iter()) {
            events.extend(server.write(A, WriteKind::Inbox, x, 0));
            events.extend(server.write(B, WriteKind::Inbox, y, 0));
            events.extend(server.write(A, WriteKind::Inbox, &FLUSH, 0));
        }
        assert_eq!(events, vec![unnamed(a), unnamed(b)]);
    }

    // Scenario (an app's session, message 1): a frame written to the inbox
    // names where its reply goes — the connector id the writer's caller
    // write named on THAT link. A central that named nobody gets no
    // address; another central's name is not lent to it; after a goodbye
    // the link names nobody again. A reply queued for the address waits
    // for the writer's next link when this one dropped, and is read there.
    #[test]
    fn an_inbox_frame_names_its_writers_connector_id_as_the_reply_address() {
        let mut server = Server::default();
        let one = [FRAGMENT_FIRST | FRAGMENT_LAST, 1];
        server.connected(A);
        server.connected(B);
        assert_eq!(
            server.write(A, WriteKind::Inbox, &one, 0),
            vec![unnamed(vec![1])]
        );
        server.write(A, WriteKind::Caller, ID, 0);
        assert_eq!(
            server.write(A, WriteKind::Inbox, &one, 0),
            vec![NearbyEvent::Frame(NearbyFrame {
                bytes: vec![1],
                reply_to: Some("c:ab01".into()),
            })]
        );
        assert_eq!(
            server.write(B, WriteKind::Inbox, &one, 0),
            vec![unnamed(vec![1])],
            "B said nothing of itself"
        );
        server.disconnected(A);
        let to = CallerId::from_peer_id("c:ab01").expect("a connector id");
        assert_eq!(server.queue(&to, b"reply".to_vec(), 1), Ok(Vec::new()));
        server.connected(A);
        server.write(A, WriteKind::Caller, ID, 2);
        assert_eq!(decode(&server.read_outbox(A, 2)), part(true, 0, b"reply"));
        server.write(A, WriteKind::Caller, &BYE, 3);
        assert_eq!(
            server.write(A, WriteKind::Inbox, &one, 3),
            vec![unnamed(vec![1])],
            "a goodbye unnames the link"
        );
    }

    // Reassembly: a disconnect drops a half payload — the sender resumes
    // at a payload start.
    #[test]
    fn a_disconnect_drops_a_half_payload() {
        let mut server = Server::default();
        server.write(A, WriteKind::Inbox, &[FRAGMENT_FIRST, 1], 0);
        server.disconnected(A);
        assert!(
            server
                .write(A, WriteKind::Inbox, &[FRAGMENT_LAST, 2], 0)
                .is_empty()
        );
    }

    // Prepared writes: a chunk at offset 0 starts afresh (what a dropped
    // long write left is not glued in front); an execute without commit
    // discards.
    #[test]
    fn prepared_writes_start_at_offset_zero_and_execute_commits() {
        let mut server = Server::default();
        server.prepare(A, WriteKind::Inbox, 0, &[FRAGMENT_FIRST | FRAGMENT_LAST, 9]);
        server.prepare(A, WriteKind::Inbox, 0, &[FRAGMENT_FIRST | FRAGMENT_LAST, 1]);
        server.prepare(A, WriteKind::Inbox, 2, &[2, 3]);
        assert_eq!(server.execute(A, true, 0), vec![unnamed(vec![1, 2, 3])]);
        server.prepare(A, WriteKind::Inbox, 0, &[FRAGMENT_FIRST | FRAGMENT_LAST, 7]);
        assert!(server.execute(A, false, 0).is_empty());
        assert!(server.execute(A, true, 0).is_empty());
    }

    // A long caller write names the connector like a plain one.
    #[test]
    fn a_prepared_caller_write_names_the_connector() {
        let mut server = Server::default();
        server.prepare(A, WriteKind::Caller, 0, &ID[..1]);
        server.prepare(A, WriteKind::Caller, 1, &ID[1..]);
        assert_eq!(server.execute(A, true, 0).len(), 1);
        assert_eq!(server.callers(0).len(), 1);
    }

    // The same caller identity twice on a link reports one Caller
    // platform event; another identity on it is new again.
    #[test]
    fn the_same_caller_twice_reports_one_platform_event() {
        let mut server = Server::default();
        let first = server.write(A, WriteKind::Caller, ID, 0);
        assert_eq!(
            first,
            vec![NearbyEvent::Caller(FoundPeer {
                address: "c:ab01".into(),
                rssi: 0,
                identity: ID.to_vec(),
                reach: Reach::Caller,
            })]
        );
        assert!(server.write(A, WriteKind::Caller, ID, 1).is_empty());
        assert_eq!(server.write(A, WriteKind::Caller, &[0xcd], 2).len(), 1);
        assert!(server.write(A, WriteKind::Caller, &[], 3).is_empty());
    }

    fn link(identity: &[u8], subscribed: bool) -> NearbyEvent {
        NearbyEvent::Link(NearbyLink {
            address: CallerId::of(identity).peer_id(),
            subscribed,
        })
    }

    // Scenario (round 54): a connector is linked to us once it is both
    // subscribed for indications and named on a link — whichever comes
    // second reports it, by its connector id; a notify subscription or a
    // second link of the same connector reports nothing more.
    #[test]
    fn a_subscribed_and_named_central_is_a_link_up() {
        let mut server = Server::default();
        server.connected(A);
        assert!(server.subscribe(A, Subscription::Indicate).is_empty());
        let named = server.write(A, WriteKind::Caller, ID, 0);
        assert_eq!(named.get(1..), Some(&[link(ID, true)][..]));
        assert!(matches!(named.first(), Some(NearbyEvent::Caller(_))));
        server.connected(B);
        server.write(B, WriteKind::Caller, ID, 0);
        assert!(server.subscribe(B, Subscription::Indicate).is_empty());
        let mut later = Server::default();
        later.connected(A);
        later.write(A, WriteKind::Caller, ID, 0);
        assert!(later.subscribe(A, Subscription::Notify).is_empty());
        assert_eq!(
            later.subscribe(A, Subscription::Indicate),
            vec![link(ID, true)]
        );
    }

    // Scenario (round 54): a linked connector is no longer linked when it
    // unsubscribes, when its link drops, when Bluetooth goes down or the
    // server closes — but not while another link of it still stands.
    #[test]
    fn its_unsubscribe_or_drop_is_a_link_down() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        assert_eq!(
            server.subscribe(A, Subscription::Off),
            vec![link(ID, false)]
        );
        assert_eq!(
            server.subscribe(A, Subscription::Indicate),
            vec![link(ID, true)]
        );
        assert_eq!(server.disconnected(A), vec![link(ID, false)]);
        linked(&mut server, A, Subscription::Indicate);
        linked(&mut server, B, Subscription::Indicate);
        assert!(server.disconnected(B).is_empty());
        assert_eq!(server.connected(A), vec![link(ID, false)]);
        linked(&mut server, A, Subscription::Indicate);
        assert_eq!(server.reset(), vec![link(ID, false)]);
        linked(&mut server, A, Subscription::Indicate);
        assert_eq!(server.close(), vec![link(ID, false)]);
        assert!(server.disconnected(A).is_empty());
    }

    // Scenario (device round 55): a named connector subscribed for
    // indications writes BYE on its caller characteristic before its
    // keeper closes the idle link — it is reported gone at once (iOS tells
    // a peripheral nothing when the link drops), what waits for it stays
    // queued for its next link, and its next caller write is fresh again.
    #[test]
    fn a_goodbye_ends_the_connectors_link() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        server.queue(&caller(), b"one".to_vec(), 0).expect("queued");
        assert_eq!(
            server.write(A, WriteKind::Caller, &BYE, 1),
            vec![link(ID, false)]
        );
        assert_eq!(server.push_next(A, 1), None, "no push to a goodbye");
        assert_eq!(decode(&server.read_outbox(A, 1)), OutboxChunk::Empty);
        server.connected(B);
        server.subscribe(B, Subscription::Indicate);
        let named = server.write(B, WriteKind::Caller, ID, 2);
        assert!(matches!(named.first(), Some(NearbyEvent::Caller(_))));
        assert_eq!(named.get(1..), Some(&[link(ID, true)][..]));
        assert_eq!(server.take_due_pushes(), vec![B]);
        assert_eq!(
            server.push_next(B, 2).map(|c| decode(&c)),
            Some(part(true, 0, b"one"))
        );
    }

    // Scenario (device round 55): a goodbye on one link of a connector
    // linked on another too reports nothing — that link still stands; a
    // goodbye from a central that never named itself names no one.
    #[test]
    fn a_goodbye_beside_a_standing_link_reports_nothing() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        linked(&mut server, B, Subscription::Indicate);
        assert!(server.write(B, WriteKind::Caller, &BYE, 1).is_empty());
        assert_eq!(server.disconnected(A), vec![link(ID, false)]);
        server.connected(A);
        assert!(server.write(A, WriteKind::Caller, &BYE, 2).is_empty());
        assert!(server.callers(2).len() == 1, "the outbox keeps its reach");
    }

    // Bluetooth down: the links go, the outboxes stay (D7) — an in-flight
    // message included; closing the server forgets them too.
    #[test]
    fn reset_keeps_the_outboxes_and_close_forgets_them() {
        let mut server = Server::default();
        linked(&mut server, A, Subscription::Indicate);
        server.queue(&caller(), b"one".to_vec(), 0).expect("queued");
        server.push_next(A, 0);
        server.reset();
        assert_eq!(server.push_next(A, 0), None);
        server.write(B, WriteKind::Caller, ID, 1);
        assert_eq!(decode(&server.read_outbox(B, 1)), part(true, 0, b"one"));
        server.close();
        assert!(server.callers(1).is_empty());
        assert_eq!(
            server.queue(&caller(), vec![1], 1),
            Err(QueueError::Unreachable)
        );
    }
}
