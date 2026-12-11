//! A [`NearbyEffects`] without a radio, for an app's tests: one phone's
//! channel with DIRECTIONAL queues, like the real radio. Advertising
//! carries only the tags; a phone's identity is served over the identity
//! characteristic (set by [`NearbyEffects::start_listener`]) and a scanner
//! reads it. The mocks have no radio link, so a test bridges two phones by
//! draining one mock's sent frames ([`MockNearby::take_sent`], each with
//! the address it was sent to) into the other's inbox
//! ([`MockNearby::deliver`], with the reply address a device would report:
//! the sender's [`MockNearby::connector_id`] when it connected to the
//! receiver). [`MockNearby::sends`] holds a
//! `send` inside the radio – a BLE write still in flight while the app goes
//! on.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::outbox::CallerId;
use crate::{FoundPeer, NearbyEffects, NearbyError, NearbyFrame, Reach};

#[derive(Default)]
pub struct MockNearby {
    /// Behind a lock like the real radio's own state: the effects take
    /// `&self`.
    radio: Mutex<Radio>,
    /// Frames this phone wrote toward a peer — the ferry's source.
    sent: Mutex<VecDeque<SentFrame>>,
    /// Frames that arrived on this phone's own inbox — the platform's
    /// queue of frames, taken by [`Self::take_arrived`].
    inbox: Mutex<VecDeque<NearbyFrame>>,
    /// The peer walked out of range after the scan: every write to it
    /// times out.
    peer_gone: bool,
    /// The gate of the sends.
    sends: SendHold,
}

/// A frame this phone sent: the address [`NearbyEffects::send`] named, and
/// the bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentFrame {
    pub to: String,
    pub bytes: Vec<u8>,
}

/// A gate a test closes to hold the mock's sends inside the radio – a BLE
/// write in flight while the app goes on (joins a hotspot first, say) –
/// and opens to let them return. Cloned handles share the gate.
#[derive(Clone, Default)]
pub struct SendHold(Arc<(Mutex<Gate>, Condvar)>);

/// A gate's state: closed or open, and the calls waiting in it.
#[derive(Default)]
struct Gate {
    held: bool,
    waiting: usize,
}

impl SendHold {
    /// From now on the sends wait inside the mock.
    pub fn hold(&self) {
        lock(&self.0.0).held = true;
    }

    /// The waiting sends, and every later one, return.
    pub fn release(&self) {
        lock(&self.0.0).held = false;
        self.0.1.notify_all();
    }

    /// How many sends wait in the gate right now.
    pub fn waiting(&self) -> usize {
        lock(&self.0.0).waiting
    }

    /// Waits until a send waits in the gate, at most `timeout`; whether one
    /// does. A test holds the gate, lets the app go on, and asks this
    /// before it looks at the app – instead of sleeping and hoping.
    pub fn wait_for_call(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut gate = lock(&self.0.0);
        while gate.waiting == 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            gate = self
                .0
                .1
                .wait_timeout(gate, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    fn wait(&self) {
        let mut gate = lock(&self.0.0);
        if !gate.held {
            return;
        }
        gate.waiting += 1;
        self.0.1.notify_all();
        while gate.held {
            gate = self.0.1.wait(gate).unwrap_or_else(PoisonError::into_inner);
        }
        gate.waiting -= 1;
        self.0.1.notify_all();
    }
}

#[derive(Default)]
struct Radio {
    advertising: bool,
    /// The rank and the owe tags the advertisement carries.
    rank: u16,
    tags: Vec<u16>,
    /// A sighting scan runs; its sightings a test reports as platform events.
    sighting: bool,
    /// This phone's identity, served on the identity characteristic and
    /// returned to a scanner as the found peer's identity; none while no
    /// listener is open.
    served_identity: Option<Vec<u8>>,
    /// Every address a [`NearbyEffects::release_links`] named, in order.
    released_links: Vec<String>,
    /// The found peer's address changes with every listener session, like
    /// the real radio's rotating address — one session, one address.
    address_epoch: u64,
    /// While set, every start – the listener's, the advertisement's, the
    /// sighting scan's – fails with it ([`MockNearby::fail_starts`]).
    failing_starts: Option<NearbyError>,
    /// While set, every write to a peer fails with it
    /// ([`MockNearby::fail_writes`]).
    failing_writes: Option<NearbyError>,
}

impl Radio {
    /// Whether a start may run: the error every start fails with, if a
    /// test set one.
    fn may_start(&self) -> Result<(), NearbyError> {
        self.failing_starts.clone().map_or(Ok(()), Err)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MockNearby {
    /// The gate of the sends: closed, a [`NearbyEffects::send`] waits
    /// inside the mock before its frames go out – a write in flight.
    pub fn sends(&self) -> SendHold {
        self.sends.clone()
    }

    /// Drains every frame this phone wrote toward a peer, each with the
    /// address it was sent to — the ferry side of the air gap.
    pub fn take_sent(&mut self) -> Vec<SentFrame> {
        lock(&self.sent).drain(..).collect()
    }

    /// Delivers a frame onto this phone's own inbox — the other ferry
    /// side; the next [`Self::take_arrived`] returns it. Its `reply_to` is
    /// what a device would report: the sender's [`Self::connector_id`] for
    /// a frame it wrote to this phone's inbox, the address this phone
    /// reaches it at for one it collected from the sender's outbox.
    pub fn deliver(&mut self, frame: NearbyFrame) {
        lock(&self.inbox).push_back(frame);
    }

    /// The connector id a peer's server names this phone by — the reply
    /// address a device reports for a frame this phone wrote to that
    /// peer's inbox: [`crate::CALLER_PEER_PREFIX`] + the hex of the
    /// identity its listener serves. `None` while no listener is open.
    pub fn connector_id(&self) -> Option<String> {
        lock(&self.radio)
            .served_identity
            .as_deref()
            .map(|identity| CallerId::of(identity).peer_id())
    }

    /// Puts frames a ferry did not deliver back at the front of the sent
    /// queue, in their order — they wait for the peer they were for.
    pub fn requeue_sent(&mut self, frames: Vec<SentFrame>) {
        let mut sent = lock(&self.sent);
        for frame in frames.into_iter().rev() {
            sent.push_front(frame);
        }
    }

    /// Takes what arrived on the inbox since the last call — what the channel
    /// reports as `NearbyEvent::Frame`s, taken in one fact by the shell's
    /// worker.
    pub fn take_arrived(&mut self) -> Vec<NearbyFrame> {
        lock(&self.inbox).drain(..).collect()
    }

    /// The rank this phone advertises ([`NearbyEffects::start_advertising`]).
    pub fn advertised_rank(&self) -> u16 {
        lock(&self.radio).rank
    }

    /// The owe tags this phone advertises.
    pub fn advertised_tags(&self) -> Vec<u16> {
        lock(&self.radio).tags.clone()
    }

    /// Every address [`NearbyEffects::release_links`] named, in order.
    pub fn released_links(&self) -> Vec<String> {
        lock(&self.radio).released_links.clone()
    }

    /// Whether a sighting scan runs ([`NearbyEffects::start_sighting`]).
    pub fn sighting(&self) -> bool {
        lock(&self.radio).sighting
    }

    /// From now on every start – the listener's, the advertisement's, the
    /// sighting scan's – fails with `error`, like a radio that is off
    /// ([`NearbyError::PoweredOff`]) or does not come up; nothing starts.
    pub fn fail_starts(&self, error: NearbyError) {
        lock(&self.radio).failing_starts = Some(error);
    }

    /// The starts work again ([`Self::fail_starts`]).
    pub fn let_starts_work(&self) {
        lock(&self.radio).failing_starts = None;
    }

    /// From now on every write to a peer ([`NearbyEffects::send`]) fails
    /// with `error`, like a radio switched off under a link
    /// ([`NearbyError::PoweredOff`]); none of its frames is sent. A send
    /// held in the gate ([`Self::sends`]) fails when it is let go.
    pub fn fail_writes(&self, error: NearbyError) {
        lock(&self.radio).failing_writes = Some(error);
    }

    /// The writes work again ([`Self::fail_writes`]).
    pub fn let_writes_work(&self) {
        lock(&self.radio).failing_writes = None;
    }

    /// Whether the listener serves an identity.
    pub fn listening(&self) -> bool {
        lock(&self.radio).served_identity.is_some()
    }

    /// The peer walks out of range: from now on every write to it fails as
    /// [`NearbyError::PeerUnreachable`], like the real radio's timeout.
    pub fn peer_walks_away(&mut self) {
        self.peer_gone = true;
    }
}

impl NearbyEffects for MockNearby {
    fn start_advertising(&self, rank: u16, owe_tags: Vec<u16>) -> Result<(), NearbyError> {
        let mut radio = lock(&self.radio);
        radio.may_start()?;
        radio.advertising = true;
        radio.rank = rank;
        radio.tags = owe_tags;
        Ok(())
    }

    fn stop_advertising(&self) -> Result<(), NearbyError> {
        lock(&self.radio).advertising = false;
        Ok(())
    }

    fn scan(&self, _: u64, _: u16) -> Result<Vec<FoundPeer>, NearbyError> {
        // A phone that advertises AND serves an identity is found; the
        // scan's identity read yields that identity. To bridge two phones'
        // mocks, a test sets the scanner's mock to advertise + serve the
        // peer's identity, then scans.
        let radio = lock(&self.radio);
        if !radio.advertising {
            return Ok(Vec::new());
        }
        Ok(radio
            .served_identity
            .iter()
            .map(|identity| FoundPeer {
                address: format!("mock-{}", radio.address_epoch),
                rssi: -42,
                identity: identity.clone(),
                reach: Reach::Connect,
            })
            .collect())
    }

    fn start_sighting(&self) -> Result<(), NearbyError> {
        let mut radio = lock(&self.radio);
        radio.may_start()?;
        radio.sighting = true;
        Ok(())
    }

    fn stop_sighting(&self) -> Result<(), NearbyError> {
        lock(&self.radio).sighting = false;
        Ok(())
    }

    fn read_identity(&self, _: String) -> Result<Vec<u8>, NearbyError> {
        // Like the scan's read: the seeded peer's identity, when seeded.
        lock(&self.radio)
            .served_identity
            .clone()
            .ok_or_else(|| NearbyError::PeerUnreachable("no identity seeded".into()))
    }

    fn collect_outbox(&self, _: String, _: u64) -> Result<bool, NearbyError> {
        // The ferry delivers straight into the inbox: nothing waits in a
        // peer's outbox.
        Ok(false)
    }

    fn hidden_when_backgrounded(&self) -> Result<bool, NearbyError> {
        Ok(false)
    }

    fn start_listener(&self, identity_payload: Vec<u8>) -> Result<(), NearbyError> {
        let mut radio = lock(&self.radio);
        radio.may_start()?;
        radio.served_identity = Some(identity_payload);
        radio.address_epoch += 1;
        Ok(())
    }

    fn stop_listener(&self) -> Result<(), NearbyError> {
        lock(&self.radio).served_identity = None;
        Ok(())
    }

    fn send(&self, address: String, frames: Vec<Vec<u8>>) -> Result<(), NearbyError> {
        self.sends.wait();
        if let Some(error) = lock(&self.radio).failing_writes.clone() {
            return Err(error);
        }
        if self.peer_gone {
            return Err(NearbyError::PeerUnreachable(
                "the write timed out".to_string(),
            ));
        }
        lock(&self.sent).extend(frames.into_iter().map(|bytes| SentFrame {
            to: address.clone(),
            bytes,
        }));
        Ok(())
    }

    fn release_links(&self, addresses: Vec<String>) -> Result<(), NearbyError> {
        lock(&self.radio).released_links.extend(addresses);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: Bluetooth is off. Every start fails with that error and
    // starts nothing; switched on again, the starts work.
    #[test]
    fn starts_fail_on_request_and_start_nothing() {
        let radio = MockNearby::default();
        radio.fail_starts(NearbyError::PoweredOff);
        assert!(matches!(
            radio.start_listener(vec![0xaa]),
            Err(NearbyError::PoweredOff)
        ));
        assert!(matches!(
            radio.start_advertising(0x3000, Vec::new()),
            Err(NearbyError::PoweredOff)
        ));
        assert!(matches!(
            radio.start_sighting(),
            Err(NearbyError::PoweredOff)
        ));
        assert!(!radio.listening());
        assert!(!radio.sighting());
        radio.let_starts_work();
        radio.start_listener(vec![0xaa]).unwrap();
        assert!(radio.listening());
    }

    // Scenario: the radio is switched off under a link. Every write fails
    // with the error the test named and sends none of its frames; working
    // again, a write sends its frames – and only those: nothing of a
    // failed write went out late.
    #[test]
    fn writes_fail_on_request_and_send_nothing() {
        let mut radio = MockNearby::default();
        radio.fail_writes(NearbyError::PoweredOff);
        for _ in 0..2 {
            assert!(matches!(
                radio.send("peer".to_string(), vec![vec![1], vec![2]]),
                Err(NearbyError::PoweredOff)
            ));
        }
        assert!(radio.take_sent().is_empty());
        radio.let_writes_work();
        radio.send("peer".to_string(), vec![vec![3]]).unwrap();
        assert_eq!(radio.take_sent(), vec![sent("peer", &[3])]);
    }

    // Scenario: a write waits inside the radio when the test makes the
    // writes fail; let go, it fails as every write does then – what the
    // radio answers is decided when the write runs, not when it was asked.
    #[test]
    fn a_held_write_let_go_fails_while_the_writes_fail() {
        let mut radio = MockNearby::default();
        let sends = radio.sends();
        sends.hold();
        std::thread::scope(|scope| {
            let radio = &radio;
            let sending = scope.spawn(move || radio.send("peer".to_string(), vec![vec![1]]));
            assert!(
                sends.wait_for_call(Duration::from_secs(5)),
                "the write waits"
            );
            radio.fail_writes(NearbyError::PoweredOff);
            sends.release();
            assert!(matches!(
                sending.join().expect("no panic"),
                Err(NearbyError::PoweredOff)
            ));
        });
        assert!(radio.take_sent().is_empty());
    }

    // Scenario: phone A opens its listener and advertises; a scan finds it
    // (its served identity, a new address per listener session); frames
    // sent are ferried to B's inbox and taken once; a peer that walked
    // away is unreachable; the released links are remembered.
    #[test]
    fn two_mocks_bridge_an_exchange_through_the_ferry() {
        let mut a = MockNearby::default();
        let mut b = MockNearby::default();
        assert_eq!(a.scan(1_000, 0xffff).unwrap(), Vec::new());
        a.start_listener(vec![0xaa]).unwrap();
        a.start_advertising(0x3000, vec![0xf001]).unwrap();
        let found = a.scan(1_000, 0xffff).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].identity, vec![0xaa]);
        assert_eq!(found[0].address, "mock-1");
        assert_eq!(a.advertised_rank(), 0x3000);
        assert_eq!(a.advertised_tags(), vec![0xf001]);
        a.start_listener(vec![0xaa]).unwrap();
        assert_eq!(a.scan(1_000, 0xffff).unwrap()[0].address, "mock-2");
        a.send("mock-2".into(), vec![vec![1], vec![2]]).unwrap();
        let ferried = a.take_sent();
        assert_eq!(ferried, vec![sent("mock-2", &[1]), sent("mock-2", &[2])]);
        for frame in ferried {
            b.deliver(NearbyFrame {
                bytes: frame.bytes,
                reply_to: a.connector_id(),
            });
        }
        let arrived = b.take_arrived();
        assert_eq!(
            arrived.iter().map(|f| f.bytes.clone()).collect::<Vec<_>>(),
            vec![vec![1], vec![2]]
        );
        assert!(b.take_arrived().is_empty());
        a.release_links(vec!["mock-2".into()]).unwrap();
        assert_eq!(a.released_links(), vec!["mock-2".to_string()]);
        a.peer_walks_away();
        assert!(matches!(
            a.send("mock-2".into(), vec![vec![3]]),
            Err(NearbyError::PeerUnreachable(_))
        ));
    }

    /// A frame sent to `to`, as the ferry takes it.
    fn sent(to: &str, bytes: &[u8]) -> SentFrame {
        SentFrame {
            to: to.into(),
            bytes: bytes.to_vec(),
        }
    }

    // Scenario (an app's session): a ferry delivers what A wrote with the
    // reply address a device's server reports for it — A's connector id,
    // made of the identity A serves —, B answers to that address, and the
    // ferry routes the answer back by it. A phone that serves nothing has
    // no connector id; frames a ferry could not deliver wait, in order,
    // with their address.
    #[test]
    fn a_reply_goes_to_the_address_its_frame_arrived_with() {
        let mut a = MockNearby::default();
        let mut b = MockNearby::default();
        assert_eq!(a.connector_id(), None);
        a.start_listener(vec![0xab, 0x01]).unwrap();
        assert_eq!(a.connector_id().as_deref(), Some("c:ab01"));
        a.send("mock-b".into(), vec![b"one".to_vec()]).unwrap();
        for frame in a.take_sent() {
            b.deliver(NearbyFrame {
                bytes: frame.bytes,
                reply_to: a.connector_id(),
            });
        }
        let arrived = b.take_arrived();
        let reply_to = arrived.first().and_then(|f| f.reply_to.clone());
        assert_eq!(reply_to.as_deref(), Some("c:ab01"));
        b.send(
            reply_to.unwrap_or_default(),
            vec![b"two".to_vec(), b"three".to_vec()],
        )
        .unwrap();
        let answer = b.take_sent();
        assert_eq!(
            answer,
            vec![sent("c:ab01", b"two"), sent("c:ab01", b"three")]
        );
        b.requeue_sent(answer.clone());
        b.send("elsewhere".into(), vec![b"four".to_vec()]).unwrap();
        assert_eq!(
            b.take_sent(),
            [answer, vec![sent("elsewhere", b"four")]].concat()
        );
    }

    // Scenario: a test closes the sends' gate: a send waits inside the radio
    // – the test sees it waiting, no sleep – while the app goes on (it
    // advertises, scans: those are not held); the gate opened, the send
    // returns, its frames go out, and nothing waits any more. An open gate
    // holds no send.
    #[test]
    fn a_held_send_waits_inside_the_radio_while_the_app_goes_on() {
        let phone = Arc::new(MockNearby::default());
        phone.sends().hold();
        assert_eq!(phone.sends().waiting(), 0);
        let sending = Arc::clone(&phone);
        let send = std::thread::spawn(move || sending.send("mock-1".into(), vec![vec![7]]));
        assert!(phone.sends().wait_for_call(Duration::from_secs(1)));
        assert_eq!(phone.sends().waiting(), 1);
        assert!(!send.is_finished(), "the send is held");
        phone
            .start_advertising(0x3000, vec![])
            .expect("advertising is not held by the sends' gate");
        assert_eq!(phone.advertised_rank(), 0x3000);
        assert!(lock(&phone.sent).is_empty(), "nothing sent yet");
        phone.sends().release();
        assert!(send.join().expect("no panic").is_ok());
        assert_eq!(phone.sends().waiting(), 0);
        assert_eq!(
            lock(&phone.sent).iter().cloned().collect::<Vec<_>>(),
            vec![sent("mock-1", &[7])]
        );
        assert!(!phone.sends().wait_for_call(Duration::from_millis(20)));
    }
}
