//! Where the platform's up-calls go: the app's [`GattEvents`] (its
//! transport, which holds the server's state), installed once per process
//! ([`install`]). The process has one GATT server, so the first install
//! stands. An up-call before the install is dropped, one that panics
//! answers its fallback — nothing unwinds into the platform — and one that
//! names a characteristic outside the open server's spec is dropped.
//!
//! The client side alike: each link a platform opened
//! ([`crate::GattPlatform::connect`]) is known here with the spec it was
//! opened with, so its up-calls name the characteristics by that spec's
//! indices, until it closed.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::{CharacteristicIndex, GattEvents, GattServerSpec, LinkId, MAX_ATT_VALUE};

static EVENTS: OnceLock<Arc<dyn GattEvents>> = OnceLock::new();

/// The spec of the server the platform serves now; `None` while none is
/// open.
static SERVED: Mutex<Option<GattServerSpec>> = Mutex::new(None);

/// The links this phone opened, each with the spec it was opened with.
static OPENED: Mutex<BTreeMap<LinkId, GattServerSpec>> = Mutex::new(BTreeMap::new());

/// Where the platform's callbacks go from now on; `false` (and the first
/// install keeps them) when one was installed before.
pub fn install(events: Arc<dyn GattEvents>) -> bool {
    EVENTS.set(events).is_ok()
}

/// The server the platform serves from now on (`None`: closed).
pub(crate) fn serve(spec: Option<GattServerSpec>) {
    *SERVED.lock().unwrap_or_else(PoisonError::into_inner) = spec;
}

/// Whether the open server's spec holds `characteristic`.
pub(crate) fn is_served(characteristic: CharacteristicIndex) -> bool {
    SERVED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|spec| spec.characteristic(characteristic).is_ok())
}

/// The open server's characteristic a platform named by its number.
pub(crate) fn served(raw: i32) -> Option<CharacteristicIndex> {
    characteristic_in(
        SERVED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref(),
        raw,
    )
}

/// A link the platform opened to a peer serving `spec`.
pub(crate) fn link_opened(link: LinkId, spec: GattServerSpec) {
    OPENED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(link, spec);
}

/// The link closed (or went): its characteristics are known no more.
pub(crate) fn link_closed(link: LinkId) {
    OPENED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&link);
}

/// Whether `link` is one this phone opened and still holds.
pub(crate) fn is_opened(link: LinkId) -> bool {
    OPENED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&link)
}

/// The characteristic a platform named by its number on a link this phone
/// opened; none for a number outside that link's spec, or a link not held.
pub(crate) fn opened(link: LinkId, raw: i32) -> Option<CharacteristicIndex> {
    characteristic_in(
        OPENED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&link),
        raw,
    )
}

/// `raw` as an index of `spec`; none outside it, or without a server.
pub(crate) fn characteristic_in(
    spec: Option<&GattServerSpec>,
    raw: i32,
) -> Option<CharacteristicIndex> {
    let raw = u8::try_from(raw).ok()?;
    spec?.index(raw).ok()
}

/// Hands one callback to the installed events — `fallback` without them.
pub(crate) fn deliver<T>(fallback: T, up: impl FnOnce(&dyn GattEvents) -> T) -> T {
    deliver_to(EVENTS.get().map(|events| &**events), fallback, up)
}

/// `fallback` also when the up-call panicked: nothing unwinds into the
/// platform.
pub(crate) fn deliver_to<T>(
    events: Option<&dyn GattEvents>,
    fallback: T,
    up: impl FnOnce(&dyn GattEvents) -> T,
) -> T {
    let Some(events) = events else {
        log::warn!(
            target: crate::LOG_TARGET,
            "a callback before the events were installed, dropped"
        );
        return fallback;
    };
    std::panic::catch_unwind(AssertUnwindSafe(|| up(events))).unwrap_or(fallback)
}

/// The value a read of `characteristic` answers with.
pub(crate) fn read_value(
    events: &dyn GattEvents,
    link: LinkId,
    characteristic: CharacteristicIndex,
) -> Option<Vec<u8>> {
    let mut out = [0u8; MAX_ATT_VALUE];
    let len = events.read(link, characteristic, &mut out);
    out.get(..len).map(<[u8]>::to_vec)
}

/// The next chunk of a push; `None` ends it.
pub(crate) fn push_value(
    events: &dyn GattEvents,
    link: LinkId,
    characteristic: CharacteristicIndex,
) -> Option<Vec<u8>> {
    let mut out = [0u8; MAX_ATT_VALUE];
    let len = events.push_next(link, characteristic, &mut out)?;
    out.get(..len).map(<[u8]>::to_vec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CharacteristicProperties, CharacteristicSpec, PushResult, Subscription};

    const SERVICE: &str = "6e400001-b5a3-f393-e0a9-e50e24dcca9e";

    /// A spec of `count` characteristics; its indices.
    fn spec(count: u8) -> (GattServerSpec, Vec<CharacteristicIndex>) {
        (0..count).fold(
            (GattServerSpec::new(SERVICE).unwrap(), Vec::new()),
            |(spec, mut indices), n| {
                let uuid = format!("6e4000{:02x}-b5a3-f393-e0a9-e50e24dcca9e", n + 2);
                let characteristic = CharacteristicSpec::new(
                    &uuid,
                    CharacteristicProperties::READ | CharacteristicProperties::WRITE,
                )
                .unwrap();
                let (spec, index) = spec.with(characteristic).unwrap();
                indices.push(index);
                (spec, indices)
            },
        )
    }

    /// Records each server callback; serves `chunk` to reads and pushes (a
    /// push ends when it is empty); panics on a write when `panics`.
    #[derive(Default)]
    struct Recorder {
        calls: Mutex<Vec<String>>,
        chunk: Vec<u8>,
        panics: bool,
    }

    impl Recorder {
        fn record(&self, call: String) {
            self.calls.lock().unwrap().push(call);
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl GattEvents for Recorder {
        fn connected(&self, link: LinkId) {
            self.record(format!("connected {}", link.0));
        }
        fn disconnected(&self, link: LinkId) {
            self.record(format!("disconnected {}", link.0));
        }
        fn mtu(&self, link: LinkId, mtu: u16) {
            self.record(format!("mtu {} {mtu}", link.0));
        }
        fn subscribe(&self, link: LinkId, c: CharacteristicIndex, subscription: Subscription) {
            self.record(format!("subscribe {} {} {subscription:?}", link.0, c.get()));
        }
        fn write(&self, link: LinkId, c: CharacteristicIndex, value: &[u8]) {
            assert!(!self.panics, "a write that panics");
            self.record(format!("write {} {} {value:?}", link.0, c.get()));
        }
        fn prepare(&self, link: LinkId, c: CharacteristicIndex, offset: u16, value: &[u8]) {
            self.record(format!("prepare {} {} {offset} {value:?}", link.0, c.get()));
        }
        fn execute(&self, link: LinkId, commit: bool) {
            self.record(format!("execute {} {commit}", link.0));
        }
        fn read(&self, _: LinkId, _: CharacteristicIndex, out: &mut [u8]) -> usize {
            out.iter_mut()
                .zip(&self.chunk)
                .map(|(slot, byte)| *slot = *byte)
                .count()
        }
        fn push_next(&self, link: LinkId, c: CharacteristicIndex, out: &mut [u8]) -> Option<usize> {
            (!self.chunk.is_empty()).then(|| self.read(link, c, out))
        }
        fn push_done(&self, link: LinkId, c: CharacteristicIndex, result: PushResult) {
            self.record(format!("push_done {} {} {result:?}", link.0, c.get()));
        }
        fn bluetooth_down(&self) {
            self.record("bluetooth_down".to_string());
        }
        fn notified(&self, _: LinkId, _: CharacteristicIndex, _: &[u8]) {}
        fn link_down(&self, _: LinkId) {}
        fn advert_seen(&self, _: &str, _: i32, _: &[u16]) {}
    }

    // Scenario: a server callback reaches the events with its values; one
    // that panics answers the fallback instead of unwinding into the
    // platform.
    #[test]
    fn a_callback_reaches_the_events_and_a_panic_stays_on_this_side() {
        let (_, indices) = spec(2);
        let caller = indices[1];
        let recorder = Recorder::default();
        deliver_to(Some(&recorder), (), |events| {
            events.write(LinkId(3), caller, &[1, 2])
        });
        assert_eq!(recorder.calls(), vec!["write 3 1 [1, 2]"]);
        let panicking = Recorder {
            panics: true,
            ..Recorder::default()
        };
        let answer = deliver_to(Some(&panicking), 7, |events| {
            events.write(LinkId(3), caller, &[]);
            8
        });
        assert_eq!(answer, 7);
    }

    // Scenario: the platform calls up before the app installed its events
    // (the server came up first): the callback is dropped and answers its
    // fallback, as a read that fails.
    #[test]
    fn an_up_call_before_install_is_dropped() {
        assert_eq!(deliver_to(None, 7, |_| 8), 7);
        let (_, indices) = spec(1);
        assert_eq!(
            deliver_to(None, None, |events| read_value(
                events,
                LinkId(1),
                indices[0]
            )),
            None
        );
    }

    // Scenario: a value of the largest MTU crosses whole, for a read and a
    // push alike; a push with nothing left ends.
    #[test]
    fn values_cross_whole() {
        let (_, indices) = spec(1);
        let full = Recorder {
            chunk: vec![0xab; MAX_ATT_VALUE],
            ..Recorder::default()
        };
        assert_eq!(
            read_value(&full, LinkId(1), indices[0]),
            Some(vec![0xab; MAX_ATT_VALUE])
        );
        assert_eq!(
            push_value(&full, LinkId(1), indices[0]),
            Some(vec![0xab; MAX_ATT_VALUE])
        );
        let empty = Recorder::default();
        assert_eq!(read_value(&empty, LinkId(1), indices[0]), Some(Vec::new()));
        assert_eq!(push_value(&empty, LinkId(1), indices[0]), None);
    }

    // Scenario: a platform names a characteristic past the open spec's end,
    // a negative one, or any while no server is open: the up-call is
    // dropped; one inside the spec is that characteristic.
    #[test]
    fn a_characteristic_index_outside_the_spec_is_refused() {
        let (spec, indices) = spec(2);
        assert_eq!(characteristic_in(Some(&spec), 1), Some(indices[1]));
        assert_eq!(characteristic_in(Some(&spec), 2), None);
        assert_eq!(characteristic_in(Some(&spec), -1), None);
        assert_eq!(characteristic_in(Some(&spec), 256), None);
        assert_eq!(characteristic_in(None, 0), None);
    }

    // Scenario: the process has one GATT server — the first install takes
    // its callbacks; a second is refused and the first keeps them.
    #[test]
    fn the_first_install_takes_the_callbacks() {
        let first = Arc::new(Recorder::default());
        assert!(install(first.clone()));
        assert!(!install(Arc::new(Recorder::default())));
        deliver((), |events| events.connected(LinkId(5)));
        deliver((), |events| events.bluetooth_down());
        assert_eq!(first.calls(), vec!["connected 5", "bluetooth_down"]);
    }

    // Scenario: the platform serves a spec; its characteristics are known
    // by number until it closes, then none is.
    #[test]
    fn the_served_spec_names_the_characteristics_until_closed() {
        let (spec, indices) = spec(2);
        serve(Some(spec));
        assert_eq!(served(1), Some(indices[1]));
        assert!(is_served(indices[0]));
        serve(None);
        assert_eq!(served(1), None);
        assert!(!is_served(indices[0]));
    }

    // Scenario: this phone opened a link to a peer serving a two-character-
    // istic spec: a push on it names the characteristic by that spec's
    // number, one past the spec's end is dropped; once the link closed,
    // nothing on it is known — and a link never opened is not either.
    #[test]
    fn an_opened_links_spec_names_its_characteristics_until_it_closed() {
        let (spec, indices) = spec(2);
        let link = LinkId(40);
        assert!(!is_opened(link));
        link_opened(link, spec);
        assert!(is_opened(link));
        assert_eq!(opened(link, 1), Some(indices[1]));
        assert_eq!(opened(link, 2), None);
        assert_eq!(opened(LinkId(41), 0), None);
        link_closed(link);
        assert!(!is_opened(link));
        assert_eq!(opened(link, 0), None);
    }
}
