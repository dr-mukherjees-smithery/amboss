use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use amboss_apple_peer_wifi::MockApplePeerWifi;
use amboss_hotspot::MockHotspot;
use amboss_wifi_aware::MockWifiAware;

use crate::{
    WireCapability, WireEffects, WireError, WireEvent, WireHandle, WireKind, WireReceivedFile,
    WireTransports,
};

/// Mock of one phone's three radios behind the wire contract: the
/// transports' own mocks ([`MockHotspot`], [`MockWifiAware`],
/// [`MockApplePeerWifi`]), reached through `Deref` for their knobs and
/// ferries (`wire.hotspot.set_can_host(false)`,
/// `wire.wifi_aware.take_sent_file()`). Starts as an Android that can host
/// (Apple's wire unavailable, as its mock does). What the platforms
/// reported waits here until the test takes it as platform events
/// ([`Self::take_events`]). A receive answers at once – the file
/// delivered for it, or [`WireError::Timeout`] – unless the test holds the
/// receives ([`Self::receives`]): then it waits on the wire, as on a phone,
/// until a ferry delivers.
pub struct MockWire {
    radios: WireCapability<MockHotspot, MockWifiAware, MockApplePeerWifi>,
    arrived: Arc<Mutex<Vec<WireEvent>>>,
    /// The gate of the receives.
    receives: ReceiveHold,
    /// While set, every send fails with it ([`Self::fail_sends`]).
    failing_sends: Mutex<Option<WireError>>,
}

/// A gate a test closes to hold the mock's receives on the wire – on a
/// phone a receive waits there, for seconds, and takes a file the moment
/// it lands. A receive that finds nothing delivered for it waits in the
/// gate until a ferry delivers its file (into the transport's mock:
/// `wire.wifi_aware.deliver_file(…)`, the hotspot's star), its wire is
/// closed ([`WireError::NotAvailable`]), the test lets its time run out
/// ([`Self::time_out`], [`WireError::Timeout`]) or opens the gate
/// ([`Self::release`], [`WireError::Timeout`]). The `timeout_ms` a receive
/// names is not waited out: no test sleeps through it.
///
/// Nothing here goes by the clock, and no test needs to look again and
/// again. A waiting receive is woken by news – a delivery (the transports'
/// mocks tell theirs, `on_delivery`), a time-out, a close, the gate
/// opened – and looks for its file first: **a file that is there wins**
/// over a time-out or a close told with it. A test waits for what it
/// needs to know, each wait woken when that changes and bounded only so a
/// stuck app fails instead of hanging:
///
/// * [`Self::wait_for_calls`] – so many receives came to wait;
/// * [`Self::wait_until_settled`] – every waiting receive has looked at
///   the latest news: it took its file and went on, ended, or found the
///   news not to be for it and waits on (a delivery for another peer);
/// * [`Self::wait_until_at_rest`] – settled, and every call into the app
///   the test marked ([`Self::calling`]) returned or waits in a receive.
///
/// [`Self::taken`] before and after tells whether a delivery was taken;
/// [`Self::waiting_for`] says whom each waiting receive waits for.
///
/// The counts mean one thing on every transport, held or not:
/// [`Self::deliveries`] are the files that arrived **for this phone** –
/// whatever put them there –, [`Self::taken`] those of them its receives
/// took, [`Self::untaken`] the ones lying there for its next receive.
/// What the phone sends itself is no delivery, on the hotspot's star
/// neither (where it lands in the same mock until a ferry pulls it out).
/// Cloned handles share the gate.
#[derive(Clone, Default)]
pub struct ReceiveHold(Arc<(Mutex<Gate>, Condvar)>);

/// A receive waiting in the gate: its wire, the id it listens as and the
/// peer it waits for ([`ReceiveHold::waiting_for`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingReceive {
    pub kind: WireKind,
    pub own_id: String,
    pub peer_id: String,
}

/// A call into the app that may lead into a receive, running until
/// dropped ([`ReceiveHold::calling`]).
#[must_use = "the call counts as running until this is dropped"]
pub struct Calling(ReceiveHold);

impl Drop for Calling {
    fn drop(&mut self) {
        lock(&self.0.0.0).calling -= 1;
        self.0.0.1.notify_all();
    }
}

/// A gate's state.
#[derive(Default)]
struct Gate {
    /// Closed: a receive with nothing delivered for it waits.
    held: bool,
    /// The receives waiting now, by the number of their call, each with
    /// the news it last looked at.
    waiting: BTreeMap<u64, (WaitingReceive, u64)>,
    /// How many receives came to wait so far.
    calls: u64,
    /// How often the waiting ones' time ran out, and each wire was closed.
    timed_out: u64,
    closed: [u64; 3],
    /// The files that arrived for this phone, and those of them its
    /// receives took.
    delivered: u64,
    taken: u64,
    /// The ids this phone sent as on the hotspot's star: a frame of one of
    /// them landing in the star's mock is its own, on its way out.
    sent_as: BTreeSet<String>,
    /// Everything a waiting receive looks again for, counted: deliveries,
    /// time-outs, closes, the gate opened.
    news: u64,
    /// The calls into the app running now ([`Calling`]).
    calling: usize,
}

impl Gate {
    /// Every waiting receive has looked at the latest news.
    fn is_settled(&self) -> bool {
        self.waiting
            .values()
            .all(|(_, looked)| *looked == self.news)
    }

    /// Settled, and every call running waits in a receive.
    fn is_at_rest(&self) -> bool {
        self.is_settled() && self.calling <= self.waiting.len()
    }
}

/// How a receive's wait in the gate ended.
enum Waited {
    /// Look again: there is news.
    Look,
    /// The gate is open, or the receive's time ran out.
    TimedOut,
    /// Its wire was closed.
    Closed,
}

/// The gate's state stays usable after a test thread panicked holding it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A wire's place in the gate's counts.
fn place(kind: WireKind) -> usize {
    match kind {
        WireKind::Hotspot => 0,
        WireKind::WifiAware => 1,
        WireKind::ApplePeerWifi => 2,
    }
}

impl ReceiveHold {
    /// From now on a receive with nothing delivered for it waits on the
    /// wire.
    pub fn hold(&self) {
        lock(&self.0.0).held = true;
    }

    /// The waiting receives end as timed out – one whose file was
    /// delivered takes it instead –, and every later one answers at once.
    pub fn release(&self) {
        self.tell(|gate| gate.held = false);
    }

    /// The time of the receives waiting now ran out: each ends as timed
    /// out – one whose file was delivered takes it instead. The gate stays
    /// closed for the next ones.
    pub fn time_out(&self) {
        self.tell(|gate| gate.timed_out += 1);
    }

    /// How many receives wait in the gate right now.
    pub fn waiting(&self) -> usize {
        lock(&self.0.0).waiting.len()
    }

    /// The receives waiting in the gate right now, in the order they came:
    /// each one's wire, the id it listens as, the peer it waits for.
    pub fn waiting_for(&self) -> Vec<WaitingReceive> {
        let gate = lock(&self.0.0);
        gate.waiting
            .values()
            .map(|(receive, _)| receive.clone())
            .collect()
    }

    /// How many receives came to wait in the gate so far – one that found
    /// its file at once is none. Taken before the test lets the app go on,
    /// for [`Self::wait_for_calls`].
    pub fn calls(&self) -> u64 {
        lock(&self.0.0).calls
    }

    /// Waits until `calls` receives came to wait in the gate in all
    /// ([`Self::calls`]), at most `within`; whether they did. One more
    /// than before: `let before = receives.calls();`, the app goes on,
    /// `receives.wait_for_calls(before + 1, within)` – a receive that
    /// waited already is not taken for the new one.
    pub fn wait_for_calls(&self, calls: u64, within: Duration) -> bool {
        self.wait_until(within, |gate| gate.calls >= calls)
    }

    /// How many files arrived for this phone so far, on any of its wires:
    /// a test's `deliver_file` into the Wi-Fi Aware or Apple peer Wi-Fi
    /// mock, a frame sent into its hotspot mock by another than itself (a
    /// ferry's, the peer's). Its own sends are none.
    pub fn deliveries(&self) -> u64 {
        lock(&self.0.0).delivered
    }

    /// How many of the arrived files this phone's receives took so far,
    /// waiting or not. The same before a delivery and once it settled
    /// ([`Self::wait_until_settled`]): no receive was for it, the file
    /// lies there for the next one. A ferry that pulls the phone's own
    /// frame out of the star takes it from the transport's mock, not
    /// through the wire: it is not counted.
    pub fn taken(&self) -> u64 {
        lock(&self.0.0).taken
    }

    /// How many files lie there for this phone untaken: arrived
    /// ([`Self::deliveries`]) and not taken by a receive ([`Self::taken`]).
    pub fn untaken(&self) -> u64 {
        let gate = lock(&self.0.0);
        gate.delivered.saturating_sub(gate.taken)
    }

    /// Waits until every waiting receive has looked at the latest news – a
    /// delivery, a time-out, a close, the gate opened –, at most `within`;
    /// whether they have. Each then took its file or ended (and waits no
    /// more), or found the news not to be for it and waits on: a delivery
    /// for another peer is told from one not looked at yet.
    pub fn wait_until_settled(&self, within: Duration) -> bool {
        self.wait_until(within, Gate::is_settled)
    }

    /// A call into the app begins, on whatever thread it then runs: it
    /// counts as running until the answer is dropped. Made **before** the
    /// thread that runs the call is spawned, and moved into it – so
    /// [`Self::wait_until_at_rest`] never takes a call not started yet for
    /// one that returned.
    pub fn calling(&self) -> Calling {
        lock(&self.0.0).calling += 1;
        Calling(self.clone())
    }

    /// Waits until the app is at rest, at most `within`; whether it is:
    /// the waiting receives are settled ([`Self::wait_until_settled`]) and
    /// every call running ([`Self::calling`]) waits in a receive – as many
    /// receives wait as calls run, or more. It takes every receive for
    /// one of the marked calls': a test that marks its calls marks all of
    /// them. After a delivery, a time-out or a close: what the news ended
    /// went on, until it returned or waits again.
    pub fn wait_until_at_rest(&self, within: Duration) -> bool {
        self.wait_until(within, Gate::is_at_rest)
    }

    /// Waits until `reached` holds of the gate, woken by every change of
    /// it, at most `within`; whether it does.
    fn wait_until(&self, within: Duration, reached: impl Fn(&Gate) -> bool) -> bool {
        let deadline = Instant::now() + within;
        let mut gate = lock(&self.0.0);
        while !reached(&gate) {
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

    /// News for the waiting receives: `change` made, they look again.
    fn tell(&self, change: impl FnOnce(&mut Gate)) {
        let mut gate = lock(&self.0.0);
        change(&mut gate);
        gate.news += 1;
        drop(gate);
        self.0.1.notify_all();
    }

    /// A file was delivered into one of the direct wires' mocks: it
    /// arrived for this phone.
    fn delivered(&self) {
        self.tell(|gate| gate.delivered += 1);
    }

    /// A frame of `sender` landed in the hotspot's mock: arrived for this
    /// phone, unless the phone sent it itself – then it only waits there
    /// for its ferry, and is news to no receive.
    fn landed_on_the_star(&self, sender: &str) {
        if lock(&self.0.0).sent_as.contains(sender) {
            return;
        }
        self.delivered();
    }

    /// This phone sends on the hotspot's star as `own_id`: told before the
    /// frame lands.
    fn sends_on_the_star_as(&self, own_id: &str) {
        lock(&self.0.0).sent_as.insert(own_id.to_string());
    }

    /// The wire of `kind` was closed: the receives waiting on it end.
    fn close(&self, kind: WireKind) {
        self.tell(|gate| gate.closed[place(kind)] += 1);
    }

    /// A receive took a file.
    fn took(&self) {
        lock(&self.0.0).taken += 1;
        self.0.1.notify_all();
    }

    /// The news so far – asked before a receive looks, so news between its
    /// look and its wait is not missed.
    fn news(&self) -> u64 {
        lock(&self.0.0).news
    }

    /// A receive that looked after the `seen` news and found nothing
    /// enters the gate; None: the gate is open.
    fn enter(&self, receive: WaitingReceive, seen: u64) -> Option<Waiting<'_>> {
        let mut gate = lock(&self.0.0);
        if !gate.held {
            return None;
        }
        gate.calls += 1;
        let call = gate.calls;
        let waiting = Waiting {
            hold: self,
            call,
            kind: receive.kind,
            timed_out: gate.timed_out,
            closed: gate.closed[place(receive.kind)],
        };
        gate.waiting.insert(call, (receive, seen));
        drop(gate);
        self.0.1.notify_all();
        Some(waiting)
    }
}

/// A receive waiting in the gate, until dropped; it remembers the ends
/// that came before it.
struct Waiting<'hold> {
    hold: &'hold ReceiveHold,
    call: u64,
    kind: WireKind,
    timed_out: u64,
    closed: u64,
}

impl Waiting<'_> {
    /// Waits in the gate, having looked after the `seen` news and found
    /// nothing, until there is news or it is told an end. News first: a
    /// file delivered with a time-out or a close is looked for before the
    /// receive ends.
    fn wait(&self, seen: u64) -> Waited {
        let mut gate = lock(&self.hold.0.0);
        let mut looked = false;
        loop {
            if gate.news != seen {
                return Waited::Look;
            }
            if gate.closed[place(self.kind)] != self.closed {
                return Waited::Closed;
            }
            if !gate.held || gate.timed_out != self.timed_out {
                return Waited::TimedOut;
            }
            if !looked {
                if let Some((_, at)) = gate.waiting.get_mut(&self.call) {
                    *at = seen;
                }
                looked = true;
                self.hold.0.1.notify_all();
            }
            gate = self
                .hold
                .0
                .1
                .wait(gate)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        lock(&self.hold.0.0).waiting.remove(&self.call);
        self.hold.0.1.notify_all();
    }
}

impl Default for MockWire {
    fn default() -> Self {
        let arrived = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&arrived);
        let receives = ReceiveHold::default();
        let (hotspot, wifi_aware, apple_peer_wifi) = (
            MockHotspot::default(),
            MockWifiAware::default(),
            MockApplePeerWifi::default(),
        );
        let told = receives.clone();
        hotspot.on_delivery(move |sender| told.landed_on_the_star(sender));
        let told = receives.clone();
        wifi_aware.on_delivery(move || told.delivered());
        let told = receives.clone();
        apple_peer_wifi.on_delivery(move || told.delivered());
        Self {
            radios: WireCapability::reporting_to(
                hotspot,
                wifi_aware,
                apple_peer_wifi,
                Arc::new(move |event| {
                    into.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(event)
                }),
            ),
            arrived,
            receives,
            failing_sends: Mutex::new(None),
        }
    }
}

impl MockWire {
    /// The gate of the receives: closed, a [`WireEffects::receive_file`]
    /// with nothing delivered for it waits on the wire until a ferry
    /// delivers ([`ReceiveHold`]).
    pub fn receives(&self) -> ReceiveHold {
        self.receives.clone()
    }

    /// From now on every [`WireEffects::send_file`] fails with `error`, on
    /// whichever wire, like a wire that drops under a transfer
    /// ([`WireError::TransferFailed`]); nothing of it is sent. Receives are
    /// not touched.
    pub fn fail_sends(&self, error: WireError) {
        *lock(&self.failing_sends) = Some(error);
    }

    /// The sends work again ([`Self::fail_sends`]).
    pub fn let_sends_work(&self) {
        *lock(&self.failing_sends) = None;
    }

    /// Plays the platform: a platform event (an iPhone's join prompt, the
    /// system stopping the hotspot), taken by the next [`Self::take_events`].
    pub fn queue_event(&self, event: WireEvent) {
        self.arrived
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }

    /// Takes the platform events reported since the last call, oldest first:
    /// the hotspot's joins, then the direct wires' attaches and what a test
    /// queued.
    pub fn take_events(&self) -> Vec<WireEvent> {
        let mut arrived: Vec<WireEvent> = self
            .radios
            .hotspot
            .take_events()
            .into_iter()
            .map(WireEvent::from)
            .collect();
        arrived.append(&mut self.arrived.lock().unwrap_or_else(PoisonError::into_inner));
        arrived
    }
}

impl Deref for MockWire {
    type Target = WireCapability<MockHotspot, MockWifiAware, MockApplePeerWifi>;

    fn deref(&self) -> &Self::Target {
        &self.radios
    }
}

impl DerefMut for MockWire {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.radios
    }
}

impl WireEffects for MockWire {
    fn transports(&self) -> Result<WireTransports, WireError> {
        self.radios.transports()
    }

    fn open(&self, kind: WireKind) -> Result<WireHandle, WireError> {
        self.radios.open(kind)
    }

    fn start_attach(&self, handle: WireHandle) -> Result<(), WireError> {
        self.radios.start_attach(handle)
    }

    fn close(&self, kind: WireKind) -> Result<(), WireError> {
        let closed = self.radios.close(kind);
        self.receives.close(kind);
        closed
    }

    fn send_file(
        &self,
        kind: WireKind,
        own_id: String,
        peer_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), WireError> {
        if let Some(error) = lock(&self.failing_sends).clone() {
            return Err(error);
        }
        if kind == WireKind::Hotspot {
            self.receives.sends_on_the_star_as(&own_id);
        }
        self.radios
            .send_file(kind, own_id, peer_id, file_name, data)
    }

    fn receive_file(
        &self,
        kind: WireKind,
        own_id: String,
        peer_id: String,
        timeout_ms: u64,
    ) -> Result<WireReceivedFile, WireError> {
        let mut waiting = None;
        loop {
            let seen = self.receives.news();
            let received =
                self.radios
                    .receive_file(kind, own_id.clone(), peer_id.clone(), timeout_ms);
            if !matches!(received, Err(WireError::Timeout)) {
                if received.is_ok() {
                    self.receives.took();
                }
                return received;
            }
            if waiting.is_none() {
                let receive = WaitingReceive {
                    kind,
                    own_id: own_id.clone(),
                    peer_id: peer_id.clone(),
                };
                waiting = self.receives.enter(receive, seen);
            }
            match waiting.as_ref().map(|waiting| waiting.wait(seen)) {
                Some(Waited::Look) => {}
                Some(Waited::Closed) => {
                    return Err(WireError::NotAvailable {
                        kind,
                        reason: "the wire was closed while receiving".to_string(),
                    });
                }
                Some(Waited::TimedOut) | None => return Err(WireError::Timeout),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{WirePhase, WirePhaseChange};
    use amboss_hotspot::HotspotEffects;

    // Scenario: an Android that can host opens the hotspot; an iPhone
    // (Apple's wire on, no hosting) attaches — the prompt and Attached
    // arrive as the hotspot wire's phases, taken once; a file sent on the
    // star is taken by its recipient only; closing stops the host.
    #[test]
    fn a_hotspot_wire_runs_from_open_to_close() {
        let host = MockWire::default();
        let mut joiner = MockWire::default();
        joiner.hotspot.set_can_host(false);
        joiner.apple_peer_wifi.set_available(true);
        joiner.hotspot.ask_before_joining();
        assert_eq!(
            joiner.transports().unwrap(),
            WireTransports {
                wifi_aware: true,
                apple_peer_wifi: true,
                hotspot_host: false,
            }
        );

        let handle = host.open(WireKind::Hotspot).unwrap();
        let WireHandle::Hotspot(credentials) = &handle else {
            panic!("a hotspot handle");
        };
        assert!(host.hotspot.is_hosting());
        joiner.start_attach(handle.clone()).unwrap();
        let key = credentials.wire_key();
        assert_eq!(
            joiner.take_events(),
            [
                WireEvent::Phase(WirePhaseChange {
                    kind: WireKind::Hotspot,
                    key: key.clone(),
                    phase: WirePhase::PromptShown,
                }),
                WireEvent::Phase(WirePhaseChange {
                    kind: WireKind::Hotspot,
                    key,
                    phase: WirePhase::Attached,
                }),
            ]
        );
        assert!(joiner.take_events().is_empty(), "taken once");

        host.send_file(
            WireKind::Hotspot,
            "host".into(),
            "joiner".into(),
            "f".into(),
            vec![1],
        )
        .unwrap();
        assert!(matches!(
            host.receive_file(WireKind::Hotspot, "other".into(), "host".into(), 0),
            Err(WireError::Timeout)
        ));
        assert_eq!(
            host.receive_file(WireKind::Hotspot, "joiner".into(), "host".into(), 0)
                .unwrap(),
            WireReceivedFile {
                peer_id: "host".to_string(),
                file_name: "f".to_string(),
                data: vec![1],
            }
        );
        host.close(WireKind::Hotspot).unwrap();
        assert!(!host.hotspot.is_hosting());
        joiner.close(WireKind::Hotspot).unwrap();
        assert!(!joiner.hotspot.is_joined());
    }

    /// `receiver`'s receive of what `sender` sends on the Wi-Fi Aware wire,
    /// on a thread of its own, as the runtime's action runs.
    fn receiving<'scope>(
        scope: &'scope std::thread::Scope<'scope, '_>,
        receiver: &'scope MockWire,
    ) -> std::thread::ScopedJoinHandle<'scope, Result<WireReceivedFile, WireError>> {
        scope.spawn(|| receiver.receive_file(WireKind::WifiAware, "b".into(), "a".into(), 20_000))
    }

    // Scenario: the test holds a phone's receives. Its receive on the
    // Wi-Fi Aware wire finds nothing and waits on the wire – 20 s on a
    // phone, here until something ends it. A ferry delivers the peer's
    // file: the waiting receive takes it. The next receive waits again;
    // the test lets its time run out: timed out, and the gate still holds
    // the one after – which ends, not available, when the wire is closed.
    // The gate opened, a receive answers at once again.
    #[test]
    fn a_held_receive_is_answered_by_a_delivery_its_timeout_or_a_close() {
        let (sender, receiver) = (MockWire::default(), MockWire::default());
        let receives = receiver.receives();
        receives.hold();
        let within = Duration::from_secs(5);
        std::thread::scope(|scope| {
            let received = receiving(scope, &receiver);
            assert!(receives.wait_for_calls(1, within), "the receive waits");
            sender
                .send_file(
                    WireKind::WifiAware,
                    "a".into(),
                    "b".into(),
                    "f".into(),
                    vec![7],
                )
                .unwrap();
            let crossed = sender.wifi_aware.take_sent_file().expect("the file sent");
            receiver.wifi_aware.deliver_file(crossed);
            assert_eq!(
                received.join().expect("no panic").unwrap(),
                WireReceivedFile {
                    peer_id: "a".to_string(),
                    file_name: "f".to_string(),
                    data: vec![7],
                }
            );
            assert_eq!(receives.waiting(), 0);

            // The hotspot's star: a ferry sends the frame into the
            // receiver's own mock, and the receive waiting there takes it.
            receiver.hotspot.start_hosting().unwrap();
            let on_the_star = scope
                .spawn(|| receiver.receive_file(WireKind::Hotspot, "b".into(), "a".into(), 20_000));
            assert!(receives.wait_for_calls(2, within));
            HotspotEffects::send_file(
                &receiver.hotspot,
                "a".into(),
                "b".into(),
                "g".into(),
                vec![8],
            )
            .unwrap();
            assert_eq!(
                on_the_star.join().expect("no panic").unwrap().file_name,
                "g"
            );

            let timed_out = receiving(scope, &receiver);
            assert!(receives.wait_for_calls(3, within));
            receives.time_out();
            assert!(matches!(
                timed_out.join().expect("no panic"),
                Err(WireError::Timeout)
            ));

            let closed = receiving(scope, &receiver);
            assert!(receives.wait_for_calls(4, within), "the gate still holds");
            receiver.close(WireKind::Hotspot).unwrap();
            assert!(receives.wait_until_settled(within));
            assert_eq!(receives.waiting(), 1, "another wire's close ends none");
            receiver.close(WireKind::WifiAware).unwrap();
            assert!(matches!(
                closed.join().expect("no panic"),
                Err(WireError::NotAvailable {
                    kind: WireKind::WifiAware,
                    ..
                })
            ));

            let released = receiving(scope, &receiver);
            assert!(receives.wait_for_calls(5, within));
            receives.release();
            assert!(matches!(
                released.join().expect("no panic"),
                Err(WireError::Timeout)
            ));
        });
        assert!(matches!(
            receiver.receive_file(WireKind::WifiAware, "b".into(), "a".into(), 20_000),
            Err(WireError::Timeout)
        ));
    }

    /// A phone hosting the hotspot's star, its receives held: Bob's.
    fn bob_hosting() -> (MockWire, ReceiveHold) {
        let bob = MockWire::default();
        bob.hotspot.start_hosting().unwrap();
        let receives = bob.receives();
        receives.hold();
        (bob, receives)
    }

    /// `bob`'s receive on the star of what `peer` sends him.
    fn from(bob: &MockWire, peer: &str) -> Result<WireReceivedFile, WireError> {
        bob.receive_file(WireKind::Hotspot, "bob".into(), peer.into(), 20_000)
    }

    /// A ferry puts `peer`'s file for Bob on his star.
    fn ferry(bob: &MockWire, peer: &str, file_name: &str) {
        let (peer, file_name) = (peer.to_string(), file_name.to_string());
        HotspotEffects::send_file(&bob.hotspot, peer, "bob".into(), file_name, vec![1]).unwrap();
    }

    /// What waits in the gate: each receive's peer.
    fn peers_waited_for(receives: &ReceiveHold) -> Vec<String> {
        let waiting = receives.waiting_for();
        waiting.into_iter().map(|receive| receive.peer_id).collect()
    }

    const WITHIN: Duration = Duration::from_secs(5);

    // Scenario: three phones. Bob's receive waits for Dave's file when
    // Carl's lands on the star. The waiting receive looks, finds nothing
    // of Dave's and waits on – and the test knows: the gate settled, the
    // same receive waits, nothing was taken. Dave's file lands: taken, the
    // receive answers with it. Carl's lay there all along: Bob's next
    // receive, for Carl, takes it without waiting.
    #[test]
    fn a_delivery_for_another_peer_is_told_from_one_not_looked_at_yet() {
        let (bob, receives) = bob_hosting();
        std::thread::scope(|scope| {
            let for_dave = scope.spawn(|| from(&bob, "dave"));
            assert!(receives.wait_for_calls(1, WITHIN));
            assert!(receives.wait_until_settled(WITHIN));

            ferry(&bob, "carl", "carls");
            assert!(receives.wait_until_settled(WITHIN));
            assert_eq!(
                receives.waiting_for(),
                [WaitingReceive {
                    kind: WireKind::Hotspot,
                    own_id: "bob".to_string(),
                    peer_id: "dave".to_string(),
                }],
                "the receive looked and waits on"
            );
            assert_eq!((receives.deliveries(), receives.taken()), (1, 0));

            ferry(&bob, "dave", "daves");
            assert!(receives.wait_until_settled(WITHIN));
            assert_eq!((receives.deliveries(), receives.taken()), (2, 1));
            assert_eq!(receives.waiting(), 0);
            assert_eq!(
                for_dave.join().expect("no panic").unwrap().file_name,
                "daves"
            );
        });
        assert_eq!(from(&bob, "carl").unwrap().file_name, "carls");
        assert_eq!((receives.calls(), receives.taken()), (1, 2));
    }

    // Scenario: what arrived for a phone is counted the same on each of
    // its wires, the gate open. On the hotspot's star Bob sends Dave a
    // file – it lies in Bob's own mock until a ferry pulls it out, and is
    // no delivery to Bob; the frame the ferry brings from Dave is one, and
    // lies there untaken until Bob's receive takes it. The ferry pulling
    // Bob's own frame out takes nothing of his.
    #[test]
    fn on_the_star_what_arrived_is_counted_and_the_phones_own_sends_are_not() {
        let bob = MockWire::default();
        bob.hotspot.start_hosting().unwrap();
        let receives = bob.receives();
        let counts = || counts(&receives);
        bob.send_file(
            WireKind::Hotspot,
            "bob".into(),
            "dave".into(),
            "bobs".into(),
            vec![2],
        )
        .unwrap();
        assert_eq!(counts(), (0, 0, 0), "his own send is no delivery");

        ferry(&bob, "dave", "daves");
        assert_eq!(counts(), (1, 0, 1));
        let outbound = bob.hotspot.receive_file("dave".into(), "bob".into(), 1_000);
        assert_eq!(outbound.unwrap().file_name, "bobs");
        assert_eq!(counts(), (1, 0, 1), "the ferry took Bob's own frame");

        assert_eq!(from(&bob, "dave").unwrap().file_name, "daves");
        assert_eq!(counts(), (1, 1, 0));
        assert!(matches!(from(&bob, "dave"), Err(WireError::Timeout)));
        assert_eq!(counts(), (1, 1, 0), "a dry receive takes nothing");
    }

    /// What `counts` says of a phone's receives: arrived, taken, untaken.
    fn counts(receives: &ReceiveHold) -> (u64, u64, u64) {
        (receives.deliveries(), receives.taken(), receives.untaken())
    }

    /// `alice` sends `bob` a file on the direct wire `kind`; nothing has
    /// crossed the air gap yet.
    fn sent_on(kind: WireKind, alice: &MockWire) {
        alice
            .send_file(kind, "alice".into(), "bob".into(), "hers".into(), vec![3])
            .unwrap();
    }

    // Scenario: the wire drops under every transfer. A send fails with the
    // error the test named, on each of the wires, and nothing of it is on
    // its way – no ferry finds a file, nothing landed on the star. Working
    // again, a send is on its way.
    #[test]
    fn sends_fail_on_request_on_every_wire_and_send_nothing() {
        let mut alice = MockWire::default();
        alice.apple_peer_wifi.set_available(true);
        alice.fail_sends(WireError::TransferFailed("dropped".to_string()));
        for kind in [
            WireKind::Hotspot,
            WireKind::WifiAware,
            WireKind::ApplePeerWifi,
        ] {
            let sent = alice.send_file(kind, "alice".into(), "bob".into(), "hers".into(), vec![3]);
            assert!(
                matches!(sent, Err(WireError::TransferFailed(ref reason)) if reason == "dropped"),
                "{kind:?}: {sent:?}"
            );
        }
        assert!(alice.wifi_aware.take_sent_file().is_none());
        assert!(alice.apple_peer_wifi.take_sent_file().is_none());
        assert!(
            alice
                .hotspot
                .receive_file("bob".into(), "alice".into(), 0)
                .is_err(),
            "nothing landed on the star"
        );

        alice.let_sends_work();
        sent_on(WireKind::WifiAware, &alice);
        assert!(alice.wifi_aware.take_sent_file().is_some());
    }

    // Scenario: Alice's sends fail while Bob's file is delivered to her:
    // her receive takes it. Failing sends leave the receives alone.
    #[test]
    fn failing_sends_leave_the_receives_alone() {
        let (alice, bob) = (MockWire::default(), MockWire::default());
        alice.fail_sends(WireError::Timeout);
        bob.send_file(
            WireKind::WifiAware,
            "bob".into(),
            "alice".into(),
            "his".into(),
            vec![7],
        )
        .unwrap();
        let crossing = bob.wifi_aware.take_sent_file().expect("the file sent");
        alice.wifi_aware.deliver_file(crossing);
        let received = alice.receive_file(WireKind::WifiAware, "alice".into(), "bob".into(), 1_000);
        assert_eq!(received.unwrap().file_name, "his");
    }

    // Scenario: the same on Wi-Fi Aware. Alice's send is no delivery – to
    // her nor, before the ferry, to Bob. The ferry delivers it into Bob's
    // mock: arrived, untaken; his receive takes it.
    #[test]
    fn on_wifi_aware_what_arrived_is_counted_and_the_phones_own_sends_are_not() {
        let (alice, bob) = (MockWire::default(), MockWire::default());
        let (hers, his) = (alice.receives(), bob.receives());
        sent_on(WireKind::WifiAware, &alice);
        assert_eq!((counts(&hers), counts(&his)), ((0, 0, 0), (0, 0, 0)));

        let crossing = alice.wifi_aware.take_sent_file().expect("the file sent");
        bob.wifi_aware.deliver_file(crossing);
        assert_eq!((counts(&hers), counts(&his)), ((0, 0, 0), (1, 0, 1)));

        let received = bob.receive_file(WireKind::WifiAware, "bob".into(), "alice".into(), 1_000);
        assert_eq!(received.unwrap().file_name, "hers");
        assert_eq!(counts(&his), (1, 1, 0));
    }

    // Scenario: the same on Apple's peer-to-peer Wi-Fi, between two
    // iPhones.
    #[test]
    fn on_apple_peer_wifi_what_arrived_is_counted_and_the_phones_own_sends_are_not() {
        let (mut alice, mut bob) = (MockWire::default(), MockWire::default());
        alice.apple_peer_wifi.set_available(true);
        bob.apple_peer_wifi.set_available(true);
        let (hers, his) = (alice.receives(), bob.receives());
        sent_on(WireKind::ApplePeerWifi, &alice);
        assert_eq!((counts(&hers), counts(&his)), ((0, 0, 0), (0, 0, 0)));

        let crossing = alice
            .apple_peer_wifi
            .take_sent_file()
            .expect("the file sent");
        bob.apple_peer_wifi.deliver_file(crossing);
        assert_eq!((counts(&hers), counts(&his)), ((0, 0, 0), (1, 0, 1)));

        let received =
            bob.receive_file(WireKind::ApplePeerWifi, "bob".into(), "alice".into(), 1_000);
        assert_eq!(received.unwrap().file_name, "hers");
        assert_eq!(counts(&his), (1, 1, 0));
    }

    // Scenario: a receive waits in the gate already when the test lets a
    // second one start. The test waits for the second by the count of the
    // calls – the one that waited before is not taken for it –, and a
    // third that never comes is not seen.
    #[test]
    fn the_receives_that_came_to_wait_are_counted() {
        let (bob, receives) = bob_hosting();
        std::thread::scope(|scope| {
            scope.spawn(|| from(&bob, "dave"));
            assert!(receives.wait_for_calls(1, WITHIN));
            let before = receives.calls();
            assert!(
                !receives.wait_for_calls(before + 1, Duration::ZERO),
                "the receive waiting already is no new call"
            );
            scope.spawn(|| from(&bob, "carl"));
            assert!(receives.wait_for_calls(before + 1, WITHIN));
            assert_eq!(peers_waited_for(&receives), ["dave", "carl"]);
            assert!(!receives.wait_for_calls(before + 2, Duration::ZERO));
            receives.release();
        });
    }

    // Scenario: a file lands and, before the waiting receive woke, its
    // time runs out – or its wire is closed, or the gate opens. The file
    // that is there wins: the receive answers with it, none ends dry with
    // its file left on the wire.
    #[test]
    fn a_delivery_wins_over_a_time_out_a_close_or_the_gate_opened() {
        let ends: [(&str, fn(&MockWire, &ReceiveHold)); 3] = [
            ("time out", |_, receives| receives.time_out()),
            ("close", |bob, _| bob.close(WireKind::Hotspot).unwrap()),
            ("release", |_, receives| receives.release()),
        ];
        for (name, end) in ends {
            let (bob, receives) = bob_hosting();
            std::thread::scope(|scope| {
                let for_dave = scope.spawn(|| from(&bob, "dave"));
                assert!(receives.wait_for_calls(1, WITHIN));
                assert!(receives.wait_until_settled(WITHIN));
                ferry(&bob, "dave", "daves");
                end(&bob, &receives);
                assert_eq!(
                    for_dave
                        .join()
                        .expect("no panic")
                        .map(|file| file.file_name)
                        .ok(),
                    Some("daves".to_string()),
                    "{name}"
                );
            });
            assert_eq!((receives.taken(), receives.waiting()), (1, 0), "{name}");
        }
    }

    // Scenario: the test runs a call into the app on a thread of its own –
    // marked as a call before the thread starts – and waits for the app to
    // rest: the call waits in a receive, for Dave. Dave's file lands; the
    // call takes it and goes on into its next receive, for Carl: at rest
    // again, there. That receive's time runs out: the call returns – at
    // rest, nothing waiting. No wait looks by the clock.
    #[test]
    fn the_app_is_at_rest_once_every_call_returned_or_waits_in_a_receive() {
        let (bob, receives) = bob_hosting();
        assert!(receives.wait_until_at_rest(Duration::ZERO), "nothing runs");
        std::thread::scope(|scope| {
            let calling = receives.calling();
            assert!(
                !receives.wait_until_at_rest(Duration::ZERO),
                "a call not started yet is not one that returned"
            );
            let call = scope.spawn(|| {
                let _calling = calling;
                (from(&bob, "dave"), from(&bob, "carl"))
            });
            assert!(receives.wait_until_at_rest(WITHIN));
            assert_eq!(peers_waited_for(&receives), ["dave"]);

            ferry(&bob, "dave", "daves");
            assert!(receives.wait_until_at_rest(WITHIN));
            assert_eq!(peers_waited_for(&receives), ["carl"]);
            assert_eq!((receives.calls(), receives.taken()), (2, 1));

            receives.time_out();
            assert!(receives.wait_until_at_rest(WITHIN));
            assert_eq!(receives.waiting(), 0);
            let (daves, carls) = call.join().expect("no panic");
            assert_eq!(daves.unwrap().file_name, "daves");
            assert!(matches!(carls, Err(WireError::Timeout)));
        });
    }

    // Scenario: a direct wire is attached by use — its attach reports
    // Attached at once, for the wire's one incarnation; one whose radio is
    // off is not available to open or attach.
    #[test]
    fn a_direct_wire_attaches_at_once_or_is_unavailable() {
        let mut wire = MockWire::default();
        assert_eq!(
            wire.open(WireKind::WifiAware).unwrap(),
            WireHandle::WifiAware
        );
        wire.start_attach(WireHandle::WifiAware).unwrap();
        assert_eq!(
            wire.take_events(),
            [WireEvent::Phase(WirePhaseChange {
                kind: WireKind::WifiAware,
                key: "wifi-aware".to_string(),
                phase: WirePhase::Attached,
            })]
        );
        assert!(matches!(
            wire.open(WireKind::ApplePeerWifi),
            Err(WireError::NotAvailable {
                kind: WireKind::ApplePeerWifi,
                ..
            })
        ));
        wire.wifi_aware.set_available(false);
        assert!(matches!(
            wire.start_attach(WireHandle::WifiAware),
            Err(WireError::NotAvailable {
                kind: WireKind::WifiAware,
                ..
            })
        ));
    }
}
