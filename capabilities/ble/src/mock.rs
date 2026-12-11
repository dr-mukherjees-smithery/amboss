//! A [`GattPlatform`] without a radio, for an app's tests: it records every
//! down-call in order and keeps the server spec it was opened with. Like
//! the platforms it refuses a push of a characteristic outside the open
//! spec. Its client side connects to any address — a peer serving the
//! whole spec, pushing as the spec says — and answers reads with what the
//! test served ([`MockGatt::serve_reads`]), nothing otherwise.
//! [`MockGatt::fail_with`] makes every fallible call fail.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::{
    BleFailure, CharacteristicIndex, CharacteristicProperties, GattPlatform, GattServerSpec,
    LinkId, LinkInfo, Subscription,
};

/// What one write without response carries on a mock link: MTU 23's.
pub const MOCK_MAX_WRITE: usize = 20;

/// One down-call, with its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MockGattCall {
    OpenServer(GattServerSpec),
    CloseServer,
    KickPush(LinkId, CharacteristicIndex),
    Connect {
        address: String,
        service: String,
    },
    Read(LinkId, CharacteristicIndex),
    Write {
        link: LinkId,
        characteristic: CharacteristicIndex,
        value: Vec<u8>,
        with_response: bool,
    },
    Subscribe(LinkId, CharacteristicIndex),
    Disconnect(LinkId),
    ScanWindow {
        service: String,
        window_ms: u64,
    },
    Advertise {
        service: String,
        uuids16: Vec<u16>,
    },
    StopAdvertising,
    StartSighting(String),
    StopSighting,
}

#[derive(Debug, Default)]
pub struct MockGatt {
    calls: Mutex<Vec<MockGattCall>>,
    served: Mutex<Option<GattServerSpec>>,
    failure: Mutex<Option<BleFailure>>,
    /// The links open now, each with the spec it was opened with.
    links: Mutex<BTreeMap<LinkId, GattServerSpec>>,
    /// What the next reads answer with, in order; empty values after.
    reads: Mutex<VecDeque<Vec<u8>>>,
}

impl MockGatt {
    /// Every down-call so far, in order.
    pub fn calls(&self) -> Vec<MockGattCall> {
        lock(&self.calls).clone()
    }

    /// The spec of the server open now.
    pub fn served(&self) -> Option<GattServerSpec> {
        lock(&self.served).clone()
    }

    /// The links open now, in the order they were opened.
    pub fn links(&self) -> Vec<LinkId> {
        lock(&self.links).keys().copied().collect()
    }

    /// What the next reads answer with, one value each, in order; a read
    /// past them answers no bytes.
    pub fn serve_reads(&self, values: impl IntoIterator<Item = Vec<u8>>) {
        lock(&self.reads).extend(values);
    }

    /// Every fallible call fails with `failure` from now on (`None`: they
    /// succeed again). A failed call is recorded too.
    pub fn fail_with(&self, failure: Option<BleFailure>) {
        *lock(&self.failure) = failure;
    }

    /// Records `call`; the failure set, if any.
    fn record(&self, call: MockGattCall) -> Result<(), BleFailure> {
        lock(&self.calls).push(call);
        lock(&self.failure).map_or(Ok(()), Err)
    }

    /// `characteristic`'s properties on the open link `link`: a link not
    /// open dropped, a characteristic outside its spec is not on the peer.
    fn on_link(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
    ) -> Result<CharacteristicProperties, BleFailure> {
        lock(&self.links)
            .get(&link)
            .ok_or(BleFailure::LinkDropped)?
            .characteristic(characteristic)
            .map(|c| c.properties())
            .map_err(|_| BleFailure::NotFound)
    }
}

impl GattPlatform for MockGatt {
    fn open_server(&self, spec: &GattServerSpec) -> Result<(), BleFailure> {
        self.record(MockGattCall::OpenServer(spec.clone()))?;
        *lock(&self.served) = Some(spec.clone());
        Ok(())
    }

    fn close_server(&self) -> Result<(), BleFailure> {
        *lock(&self.served) = None;
        self.record(MockGattCall::CloseServer)
    }

    fn kick_push(&self, link: LinkId, characteristic: CharacteristicIndex) {
        let served = lock(&self.served)
            .as_ref()
            .is_some_and(|spec| spec.characteristic(characteristic).is_ok());
        if served {
            lock(&self.calls).push(MockGattCall::KickPush(link, characteristic));
        }
    }

    fn connect(
        &self,
        address: &str,
        spec: &GattServerSpec,
        _: u64,
    ) -> Result<LinkInfo, BleFailure> {
        self.record(MockGattCall::Connect {
            address: address.to_owned(),
            service: spec.service().to_owned(),
        })?;
        let mut links = lock(&self.links);
        let link = links
            .keys()
            .next_back()
            .map_or(LinkId(1), |last| LinkId(last.0 + 1));
        links.insert(link, spec.clone());
        Ok(LinkInfo {
            link,
            max_write: MOCK_MAX_WRITE,
            present: spec.characteristics().map(|(index, _)| index).collect(),
            indicating: spec
                .characteristics()
                .filter(|(_, c)| c.properties().contains(CharacteristicProperties::INDICATE))
                .map(|(index, _)| index)
                .collect(),
        })
    }

    fn read(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        _: u64,
    ) -> Result<Vec<u8>, BleFailure> {
        self.record(MockGattCall::Read(link, characteristic))?;
        self.on_link(link, characteristic)?;
        Ok(lock(&self.reads).pop_front().unwrap_or_default())
    }

    fn write(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        value: &[u8],
        with_response: bool,
        _: u64,
    ) -> Result<(), BleFailure> {
        self.record(MockGattCall::Write {
            link,
            characteristic,
            value: value.to_vec(),
            with_response,
        })?;
        self.on_link(link, characteristic).map(drop)
    }

    fn subscribe(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        _: u64,
    ) -> Result<Subscription, BleFailure> {
        self.record(MockGattCall::Subscribe(link, characteristic))?;
        let properties = self.on_link(link, characteristic)?;
        if properties.contains(CharacteristicProperties::INDICATE) {
            Ok(Subscription::Indicate)
        } else if properties.contains(CharacteristicProperties::NOTIFY) {
            Ok(Subscription::Notify)
        } else {
            Err(BleFailure::NotFound)
        }
    }

    fn disconnect(&self, link: LinkId) {
        lock(&self.links).remove(&link);
        lock(&self.calls).push(MockGattCall::Disconnect(link));
    }

    fn scan_window(&self, service: &str, window_ms: u64) -> Result<(), BleFailure> {
        self.record(MockGattCall::ScanWindow {
            service: service.to_owned(),
            window_ms,
        })
    }

    fn advertise(&self, service: &str, uuids16: &[u16]) -> Result<(), BleFailure> {
        self.record(MockGattCall::Advertise {
            service: service.to_owned(),
            uuids16: uuids16.to_vec(),
        })
    }

    fn stop_advertising(&self) -> Result<(), BleFailure> {
        self.record(MockGattCall::StopAdvertising)
    }

    fn start_sighting(&self, service: &str) -> Result<(), BleFailure> {
        self.record(MockGattCall::StartSighting(service.to_owned()))
    }

    fn stop_sighting(&self) -> Result<(), BleFailure> {
        self.record(MockGattCall::StopSighting)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CharacteristicProperties, CharacteristicSpec};

    const SERVICE: &str = "6E400001-B5A3-F393-E0A9-E50E24DCCA9E";
    const WRITTEN: &str = "6E400002-B5A3-F393-E0A9-E50E24DCCA9E";
    const FIXED: &str = "6E400003-B5A3-F393-E0A9-E50E24DCCA9E";

    fn spec() -> (GattServerSpec, CharacteristicIndex, CharacteristicIndex) {
        let (spec, written) = GattServerSpec::new(SERVICE)
            .unwrap()
            .with(CharacteristicSpec::new(WRITTEN, CharacteristicProperties::WRITE).unwrap())
            .unwrap();
        let (spec, fixed) = spec
            .with(CharacteristicSpec::fixed(FIXED, vec![1, 2]).unwrap())
            .unwrap();
        (spec, written, fixed)
    }

    // Scenario: a GattServerSpec reaches the platform in order, each
    // characteristic with its properties and value; what the app advertises
    // and scans for follows as it called it.
    #[test]
    fn a_spec_reaches_the_platform_in_order() {
        let (spec, written, fixed) = spec();
        let gatt = MockGatt::default();
        gatt.open_server(&spec).unwrap();
        gatt.advertise(SERVICE, &[0x3001, 0xf001]).unwrap();
        gatt.start_sighting(SERVICE).unwrap();
        let served = gatt.served().unwrap();
        let listed: Vec<_> = served
            .characteristics()
            .map(|(index, c)| (index, c.uuid(), c.properties(), c.value()))
            .collect();
        assert_eq!(
            listed,
            vec![
                (written, WRITTEN, CharacteristicProperties::WRITE, None),
                (
                    fixed,
                    FIXED,
                    CharacteristicProperties::READ,
                    Some(&[1u8, 2][..])
                ),
            ]
        );
        assert_eq!(
            gatt.calls(),
            vec![
                MockGattCall::OpenServer(spec),
                MockGattCall::Advertise {
                    service: SERVICE.into(),
                    uuids16: vec![0x3001, 0xf001],
                },
                MockGattCall::StartSighting(SERVICE.into()),
            ]
        );
    }

    // Scenario: the app kicks a push of a characteristic its open server
    // lacks (an index of another spec), or with no server open: refused,
    // nothing is pushed.
    #[test]
    fn a_push_outside_the_spec_is_refused() {
        let (_, written, fixed) = spec();
        let (short, _) = GattServerSpec::new(SERVICE)
            .unwrap()
            .with(CharacteristicSpec::new(WRITTEN, CharacteristicProperties::WRITE).unwrap())
            .unwrap();
        let gatt = MockGatt::default();
        gatt.kick_push(LinkId(1), written);
        gatt.open_server(&short).unwrap();
        gatt.kick_push(LinkId(1), fixed);
        gatt.kick_push(LinkId(1), written);
        assert_eq!(
            gatt.calls(),
            vec![
                MockGattCall::OpenServer(short),
                MockGattCall::KickPush(LinkId(1), written),
            ]
        );
        gatt.close_server().unwrap();
        assert_eq!(gatt.served(), None);
    }

    // Scenario: an app connects to a peer serving the spec, reads what the
    // test served (then nothing), writes, subscribes — indications on an
    // indicating characteristic, none on one without a CCCD — and
    // disconnects: a call on the closed link is a dropped link, every call
    // recorded in order.
    #[test]
    fn a_client_session_runs_on_a_mock_link() {
        let (spec, written, fixed) = spec();
        let (spec, pushed) = spec
            .with(
                CharacteristicSpec::new(
                    "6E400004-B5A3-F393-E0A9-E50E24DCCA9E",
                    CharacteristicProperties::READ | CharacteristicProperties::INDICATE,
                )
                .unwrap(),
            )
            .unwrap();
        let gatt = MockGatt::default();
        gatt.serve_reads([vec![9]]);
        let info = gatt.connect("AA:BB", &spec, 1_000).unwrap();
        assert_eq!(info.link, LinkId(1));
        assert_eq!(info.max_write, MOCK_MAX_WRITE);
        assert_eq!(info.present, vec![written, fixed, pushed]);
        assert_eq!(info.indicating, vec![pushed]);
        assert_eq!(gatt.read(info.link, fixed, 1_000), Ok(vec![9]));
        assert_eq!(gatt.read(info.link, fixed, 1_000), Ok(Vec::new()));
        assert_eq!(gatt.write(info.link, written, &[1], true, 1_000), Ok(()));
        assert_eq!(
            gatt.subscribe(info.link, pushed, 1_000),
            Ok(Subscription::Indicate)
        );
        assert_eq!(
            gatt.subscribe(info.link, fixed, 1_000),
            Err(BleFailure::NotFound)
        );
        let second = gatt.connect("CC:DD", &spec, 1_000).unwrap();
        assert_eq!(second.link, LinkId(2));
        assert_eq!(gatt.links(), vec![LinkId(1), LinkId(2)]);
        gatt.disconnect(info.link);
        assert_eq!(
            gatt.read(info.link, fixed, 1_000),
            Err(BleFailure::LinkDropped)
        );
        assert_eq!(gatt.links(), vec![LinkId(2)]);
        assert_eq!(gatt.calls().len(), 9);
        assert!(matches!(
            gatt.calls().first(),
            Some(MockGattCall::Connect { address, .. }) if address == "AA:BB"
        ));
    }

    // Scenario: Bluetooth is off — every fallible call fails with it, and
    // the server is not taken as open.
    #[test]
    fn a_set_failure_fails_every_call() {
        let (spec, _, _) = spec();
        let gatt = MockGatt::default();
        gatt.fail_with(Some(BleFailure::PoweredOff));
        assert_eq!(gatt.open_server(&spec), Err(BleFailure::PoweredOff));
        assert_eq!(gatt.advertise(SERVICE, &[]), Err(BleFailure::PoweredOff));
        assert_eq!(gatt.served(), None);
        gatt.fail_with(None);
        assert_eq!(gatt.advertise(SERVICE, &[]), Ok(()));
    }
}
