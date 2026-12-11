use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::{
    HotspotCredentials, HotspotEffects, HotspotError, HotspotEvent, HotspotJoinPhase,
    HotspotReceivedFile,
};

/// One frame in the mock star: a file addressed to a specific peer.
struct MockFrame {
    recipient_id: String,
    file: HotspotReceivedFile,
}

/// Who hears a frame landing in a mock's inbox, with its sender's id
/// ([`MockHotspot::on_delivery`]).
type DeliveryListener = Box<dyn Fn(&str) + Send + Sync>;

/// The port the next mock hotspot starts on.
static NEXT_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(7777);

/// Loopback double for [`HotspotEffects`]: `send_file` lands in this
/// instance's own inbox, and integration tests play the air gap by ferrying
/// frames between two personas' mocks (receive from one, send into the
/// other). Frames carry sender + recipient ids, so `receive_file`'s
/// per-peer filter works like the real star. A join's phases wait here
/// until the test takes them as platform events ([`Self::take_events`]). A stop
/// that does not take – the hotspot left standing, handed back by the next
/// start – is played on request ([`Self::ignore_stops`]), and so is a
/// hotspot that does not come up ([`Self::fail_starts`]).
pub struct MockHotspot {
    can_host: bool,
    hosting: Mutex<Option<HotspotCredentials>>,
    joined: Mutex<Option<HotspotCredentials>>,
    inbox: Mutex<VecDeque<MockFrame>>,
    /// What the platform reported, until the test's worker takes it as
    /// platform events (see [`Self::queue_event`]).
    arrived: Mutex<Vec<HotspotEvent>>,
    /// A join asks the user first ([`Self::ask_before_joining`]).
    join_prompts: Mutex<bool>,
    /// While set, a stop does not take ([`Self::ignore_stops`]).
    ignoring_stops: Mutex<bool>,
    /// While set, a start fails with it ([`Self::fail_starts`]).
    failing_starts: Mutex<Option<HotspotError>>,
    /// Whom a frame landing in the inbox is told ([`Self::on_delivery`]).
    on_delivery: Mutex<Option<DeliveryListener>>,
}

impl Default for MockHotspot {
    fn default() -> Self {
        Self {
            can_host: true,
            hosting: Mutex::new(None),
            joined: Mutex::new(None),
            inbox: Mutex::new(VecDeque::new()),
            arrived: Mutex::new(Vec::new()),
            join_prompts: Mutex::new(false),
            ignoring_stops: Mutex::new(false),
            failing_starts: Mutex::new(None),
            on_delivery: Mutex::new(None),
        }
    }
}

/// The mock's state stays usable after a test thread panicked holding it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MockHotspot {
    /// Simulates a device that cannot host a local-only hotspot (iOS, or
    /// Android below API 26) — tests flip this to exercise the host pick
    /// and the no-transport-at-all gate.
    pub fn set_can_host(&mut self, can_host: bool) {
        self.can_host = can_host;
    }

    fn mock_credentials() -> HotspotCredentials {
        HotspotCredentials {
            ssid: "AmbossHotspot-mock".to_string(),
            passphrase: "mock-passphrase".to_string(),
            // TEST-NET-1 address — clearly fake, never routable.
            host_ip: "192.0.2.1".to_string(),
            // Every start is a new incarnation on a new port, as a
            // real host's next hotspot is: a done hotspot's key never
            // returns.
            port: NEXT_PORT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    fn attached(&self) -> bool {
        lock(&self.hosting).is_some() || lock(&self.joined).is_some()
    }

    /// Plays the platform: a platform event (an iPhone's join prompt, the
    /// system stopping the hotspot), taken by the next [`Self::take_events`].
    pub fn queue_event(&self, event: HotspotEvent) {
        lock(&self.arrived).push(event);
    }

    /// Plays an iPhone: every join asks the user first, so it reports
    /// `PromptShown` ahead of `Attached`, as the real capability does.
    pub fn ask_before_joining(&self) {
        *lock(&self.join_prompts) = true;
    }

    /// `told` hears every frame landing in the inbox, after it lies there,
    /// with its sender's id – the star is one inbox: this device's own
    /// sends land in it as a ferry's frames do, and only the sender tells
    /// them apart. A receive waiting for a frame looks again (`MockWire`'s
    /// held receive). One listener: a later one replaces it.
    pub fn on_delivery(&self, told: impl Fn(&str) + Send + Sync + 'static) {
        *lock(&self.on_delivery) = Some(Box::new(told));
    }

    /// From now on a stop does not take: [`HotspotEffects::stop_hosting`]
    /// answers `Ok` and leaves the hotspot standing, like a platform whose
    /// last hotspot still shuts down – so the next
    /// [`HotspotEffects::start_hosting`] hands that one back, its key the
    /// one a peer may hold as done.
    pub fn ignore_stops(&self) {
        *lock(&self.ignoring_stops) = true;
    }

    /// The stops take again ([`Self::ignore_stops`]).
    pub fn let_stops_work(&self) {
        *lock(&self.ignoring_stops) = false;
    }

    /// From now on every [`HotspotEffects::start_hosting`] fails with
    /// `error`, like a platform that does not bring its hotspot up; nothing
    /// is hosted by it. A hotspot that stands already stays, and joining
    /// another phone's hotspot ([`HotspotEffects::start_attach`]) works as
    /// before.
    pub fn fail_starts(&self, error: HotspotError) {
        *lock(&self.failing_starts) = Some(error);
    }

    /// The starts work again ([`Self::fail_starts`]).
    pub fn let_starts_work(&self) {
        *lock(&self.failing_starts) = None;
    }

    /// Takes the platform events reported since the last call, oldest first.
    pub fn take_events(&self) -> Vec<HotspotEvent> {
        std::mem::take(&mut *lock(&self.arrived))
    }

    /// Whether this device hosts a hotspot right now.
    pub fn is_hosting(&self) -> bool {
        lock(&self.hosting).is_some()
    }

    /// Whether this device is on a peer's hotspot right now.
    pub fn is_joined(&self) -> bool {
        lock(&self.joined).is_some()
    }

    fn queue_phase(&self, credentials: &HotspotCredentials, phase: HotspotJoinPhase) {
        self.queue_event(HotspotEvent::Join {
            key: credentials.wire_key(),
            phase,
        });
    }
}

impl HotspotEffects for MockHotspot {
    fn can_host(&self) -> Result<bool, HotspotError> {
        Ok(self.can_host)
    }

    fn start_hosting(&self) -> Result<HotspotCredentials, HotspotError> {
        if !self.can_host {
            return Err(HotspotError::NotSupported);
        }
        if let Some(error) = lock(&self.failing_starts).clone() {
            return Err(error);
        }
        let credentials = lock(&self.hosting)
            .get_or_insert_with(Self::mock_credentials)
            .clone();
        Ok(credentials)
    }

    fn stop_hosting(&self) -> Result<(), HotspotError> {
        if !*lock(&self.ignoring_stops) {
            *lock(&self.hosting) = None;
        }
        Ok(())
    }

    fn start_attach(&self, credentials: HotspotCredentials) -> Result<(), HotspotError> {
        // The mock joins at once: Attached is reported right away — after
        // the prompt, where the user is asked.
        if *lock(&self.join_prompts) {
            self.queue_phase(&credentials, HotspotJoinPhase::PromptShown);
        }
        self.queue_phase(&credentials, HotspotJoinPhase::Attached);
        *lock(&self.joined) = Some(credentials);
        Ok(())
    }

    fn leave(&self) -> Result<(), HotspotError> {
        *lock(&self.joined) = None;
        Ok(())
    }

    fn send_file(
        &self,
        sender_id: String,
        recipient_id: String,
        file_name: String,
        data: Vec<u8>,
    ) -> Result<(), HotspotError> {
        if !self.attached() {
            return Err(HotspotError::NotAvailable(
                "not hosting and not joined".to_string(),
            ));
        }
        let sent_by = sender_id.clone();
        lock(&self.inbox).push_back(MockFrame {
            recipient_id,
            file: HotspotReceivedFile {
                sender_id,
                file_name,
                data,
            },
        });
        if let Some(told) = &*lock(&self.on_delivery) {
            told(&sent_by);
        }
        Ok(())
    }

    fn receive_file(
        &self,
        recipient_id: String,
        sender_id: String,
        _timeout_ms: u64,
    ) -> Result<HotspotReceivedFile, HotspotError> {
        let mut inbox = lock(&self.inbox);
        inbox
            .iter()
            .position(|frame| {
                frame.recipient_id == recipient_id && frame.file.sender_id == sender_id
            })
            .and_then(|index| inbox.remove(index))
            .map(|frame| frame.file)
            .ok_or(HotspotError::Timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: the mock plays an iPhone's join of `ssid:port` — the prompt,
    // then Attached, each taken once; a hotspot the mock hosts gets a new
    // port every time, so its key never returns.
    #[test]
    fn a_join_reports_prompt_and_attached_for_ssid_and_port() {
        let host = MockHotspot::default();
        let credentials = host.start_hosting().unwrap();
        let joiner = MockHotspot::default();
        joiner.ask_before_joining();
        joiner.start_attach(credentials.clone()).unwrap();
        let key = format!("AmbossHotspot-mock:{}", credentials.port);
        assert_eq!(
            joiner.take_events(),
            [
                HotspotEvent::Join {
                    key: key.clone(),
                    phase: HotspotJoinPhase::PromptShown,
                },
                HotspotEvent::Join {
                    key,
                    phase: HotspotJoinPhase::Attached,
                },
            ]
        );
        assert!(joiner.take_events().is_empty(), "taken once");
        assert!(joiner.is_joined());

        host.stop_hosting().unwrap();
        let next = host.start_hosting().unwrap();
        assert_ne!(next.wire_key(), credentials.wire_key());
    }

    // Scenario: the platform's last hotspot still shuts down: a stop
    // answers well and does not take. The hotspot stands, and every start
    // hands the same one back – the key a peer holds as done –, however
    // often it is stopped and started. Once the stops take again, a stop
    // ends it and the next start is a new hotspot.
    #[test]
    fn a_stop_does_not_take_on_request_and_the_start_hands_the_hotspot_back() {
        let host = MockHotspot::default();
        let done = host.start_hosting().unwrap();
        host.ignore_stops();
        for _ in 0..3 {
            host.stop_hosting().unwrap();
            assert!(host.is_hosting(), "the stop did not take");
            assert_eq!(host.start_hosting().unwrap(), done);
        }
        host.let_stops_work();
        host.stop_hosting().unwrap();
        assert!(!host.is_hosting());
        assert_ne!(host.start_hosting().unwrap().wire_key(), done.wire_key());
    }

    // Scenario: the platform does not bring the hotspot up. Every start
    // fails with the error the test named, however often it is tried, and
    // hosts nothing; joining another phone's hotspot still works. Working
    // again, a start hosts.
    #[test]
    fn starts_fail_on_request_and_host_nothing() {
        let phone = MockHotspot::default();
        phone.fail_starts(HotspotError::HostingFailed("no hotspot".to_string()));
        for _ in 0..3 {
            assert!(matches!(
                phone.start_hosting(),
                Err(HotspotError::HostingFailed(reason)) if reason == "no hotspot"
            ));
            assert!(!phone.is_hosting());
        }
        let other = MockHotspot::default();
        let credentials = other.start_hosting().unwrap();
        phone.start_attach(credentials).unwrap();
        assert!(phone.is_joined(), "a join is no start of the own hotspot");

        phone.let_starts_work();
        phone.start_hosting().unwrap();
        assert!(phone.is_hosting());
    }

    // Scenario: a hotspot stands; from then on the starts fail. The one
    // standing is not taken down by that – a stop ends it, and no start
    // brings it back.
    #[test]
    fn a_failing_start_leaves_a_standing_hotspot() {
        let phone = MockHotspot::default();
        phone.start_hosting().unwrap();
        phone.fail_starts(HotspotError::Timeout);
        assert!(matches!(phone.start_hosting(), Err(HotspotError::Timeout)));
        assert!(phone.is_hosting());
        phone.stop_hosting().unwrap();
        assert!(matches!(phone.start_hosting(), Err(HotspotError::Timeout)));
        assert!(!phone.is_hosting());
    }

    // Scenario: a file sent into the mock waits for its recipient and its
    // sender; another peer's receive does not take it.
    #[test]
    fn a_frame_is_taken_by_its_recipient_only() {
        let hotspot = MockHotspot::default();
        assert!(matches!(
            hotspot.send_file("a".into(), "b".into(), "f".into(), vec![1]),
            Err(HotspotError::NotAvailable(_))
        ));
        hotspot.start_hosting().unwrap();
        hotspot
            .send_file("a".into(), "b".into(), "f".into(), vec![1])
            .unwrap();
        assert!(matches!(
            hotspot.receive_file("c".into(), "a".into(), 0),
            Err(HotspotError::Timeout)
        ));
        assert_eq!(
            hotspot.receive_file("b".into(), "a".into(), 0).unwrap(),
            HotspotReceivedFile {
                sender_id: "a".to_string(),
                file_name: "f".to_string(),
                data: vec![1],
            }
        );
    }
}
