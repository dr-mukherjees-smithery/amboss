//! The Bluetooth primitives a platform offers an app's transport (down,
//! [`GattPlatform`]) and the callbacks it delivers to it (up,
//! [`GattEvents`]). The transport's logic is the app's; a platform keeps its
//! GATT / CoreBluetooth objects, connects, discovers, answers requests and
//! paces sends.
//!
//! An up-call never blocks: it holds the transport's state for one chunk's
//! work and returns. Bytes an up-call hands back go into a caller-owned
//! buffer of at most [`MAX_ATT_VALUE`] bytes.

use std::num::{NonZeroU32, NonZeroU64};
use std::ops::BitOr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The largest MTU a link agrees on: every ATT value fits a buffer of it.
pub const MAX_ATT_VALUE: usize = 517;

/// GATT's attribute value limit, whatever the MTU: at 517 a write could
/// carry 514 bytes, and Android refuses one past 512.
pub const MAX_ATTRIBUTE_VALUE: usize = 512;

/// A platform's handle for one GATT connection, stable while it stands:
/// on the server side a central, on the client side a peripheral.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LinkId(pub u32);

/// What a central asked for on a characteristic's CCCD.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Subscription {
    #[default]
    Off,
    /// Unconfirmed pushes — success means queued locally only.
    Notify,
    /// Each push confirmed by the central.
    Indicate,
}

/// How a pushed chunk ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushResult {
    /// The central confirmed the indication.
    Confirmed,
    /// Not confirmed in time, refused, or the link went: the chunk was not
    /// delivered.
    Unconfirmed,
    /// The stack took the indication and reports no confirmation per
    /// chunk (iOS confirms at the link layer only).
    Queued,
}

/// Why a platform primitive failed — typed, never a message to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BleFailure {
    #[error("Bluetooth not supported on this device")]
    NotSupported,
    #[error("Bluetooth is powered off")]
    PoweredOff,
    #[error("Bluetooth permission denied")]
    PermissionDenied,
    #[error("Bluetooth operation timed out")]
    Timeout,
    /// The link went away under the operation — worth another attempt,
    /// unlike a peer that answered with an error.
    #[error("Bluetooth link dropped")]
    LinkDropped,
    /// The peer lacks the service or the characteristic.
    #[error("Bluetooth service or characteristic not found on the peer")]
    NotFound,
    /// The local stack would not start the operation.
    #[error("Bluetooth stack refused the operation")]
    Refused,
    /// The peer answered with an ATT / GATT error status.
    #[error("Bluetooth peer answered status {0}")]
    Status(u8),
}

/// Why a server description or a limit was refused.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BleConfigError {
    #[error("`{0}` is no 128-bit UUID (8-4-4-4-12 hex digits)")]
    NotAUuid(String),
    #[error("the characteristic {0} is in the server twice")]
    DuplicateCharacteristic(String),
    #[error("a fixed value of {0} bytes exceeds GATT's {MAX_ATTRIBUTE_VALUE}")]
    ValueTooLong(usize),
    #[error("a server serves at most 256 characteristics")]
    TooManyCharacteristics,
    #[error("characteristic {0} is outside the server's spec")]
    OutsideSpec(u8),
    #[error("MTU {0} is outside 23..=517")]
    MtuOutOfRange(u16),
}

/// What a characteristic offers, as Bluetooth numbers it (the bits Android's
/// `PROPERTY_*` and CoreBluetooth's `CBCharacteristicProperties` use);
/// combined with `|`. Never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CharacteristicProperties(u8);

impl CharacteristicProperties {
    pub const READ: Self = Self(0x02);
    pub const WRITE_WITHOUT_RESPONSE: Self = Self(0x04);
    pub const WRITE: Self = Self(0x08);
    pub const NOTIFY: Self = Self(0x10);
    pub const INDICATE: Self = Self(0x20);

    /// The Bluetooth property bits.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Whether every property of `other` is in `self`.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for CharacteristicProperties {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A characteristic's place in its [`GattServerSpec`]: handed out by
/// [`GattServerSpec::with`], or checked against the spec by
/// [`GattServerSpec::index`]. The app names its characteristics by these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CharacteristicIndex(u8);

impl CharacteristicIndex {
    /// The position in the spec, as it crosses to the platform.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// One characteristic of a GATT server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacteristicSpec {
    uuid: String,
    properties: CharacteristicProperties,
    value: Option<Vec<u8>>,
}

impl CharacteristicSpec {
    /// A characteristic the app answers: reads (offset 0), writes and the
    /// CCCD reach it through [`GattEvents`]; one that notifies or indicates
    /// gets a CCCD.
    pub fn new(uuid: &str, properties: CharacteristicProperties) -> Result<Self, BleConfigError> {
        Ok(Self {
            uuid: checked_uuid(uuid)?,
            properties,
            value: None,
        })
    }

    /// A readable characteristic the platform serves itself: `value` for
    /// every read, long reads by offset included.
    pub fn fixed(uuid: &str, value: Vec<u8>) -> Result<Self, BleConfigError> {
        if value.len() > MAX_ATTRIBUTE_VALUE {
            return Err(BleConfigError::ValueTooLong(value.len()));
        }
        Ok(Self {
            uuid: checked_uuid(uuid)?,
            properties: CharacteristicProperties::READ,
            value: Some(value),
        })
    }

    /// The UUID, as the app spelled it.
    pub fn uuid(&self) -> &str {
        &self.uuid
    }

    pub fn properties(&self) -> CharacteristicProperties {
        self.properties
    }

    /// The fixed value the platform serves; `None` when reads reach the app.
    pub fn value(&self) -> Option<&[u8]> {
        self.value.as_deref()
    }
}

/// The GATT server an app opens: its primary service and, in order, its
/// characteristics. The platform builds the attribute table in this order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GattServerSpec {
    service: String,
    characteristics: Vec<CharacteristicSpec>,
}

impl GattServerSpec {
    /// A server of `service` without characteristics yet.
    pub fn new(service: &str) -> Result<Self, BleConfigError> {
        Ok(Self {
            service: checked_uuid(service)?,
            characteristics: Vec::new(),
        })
    }

    /// The spec with `characteristic` appended, and its index.
    pub fn with(
        mut self,
        characteristic: CharacteristicSpec,
    ) -> Result<(Self, CharacteristicIndex), BleConfigError> {
        if self.index_of(characteristic.uuid()).is_some() {
            return Err(BleConfigError::DuplicateCharacteristic(characteristic.uuid));
        }
        let index = u8::try_from(self.characteristics.len())
            .map_err(|_| BleConfigError::TooManyCharacteristics)?;
        self.characteristics.push(characteristic);
        Ok((self, CharacteristicIndex(index)))
    }

    /// The service UUID, as the app spelled it.
    pub fn service(&self) -> &str {
        &self.service
    }

    /// Every characteristic with its index, in order.
    pub fn characteristics(
        &self,
    ) -> impl Iterator<Item = (CharacteristicIndex, &CharacteristicSpec)> {
        (0..=u8::MAX)
            .zip(&self.characteristics)
            .map(|(index, characteristic)| (CharacteristicIndex(index), characteristic))
    }

    /// The characteristic at `index`; an index of another, longer spec is
    /// refused.
    pub fn characteristic(
        &self,
        index: CharacteristicIndex,
    ) -> Result<&CharacteristicSpec, BleConfigError> {
        self.characteristics
            .get(usize::from(index.0))
            .ok_or(BleConfigError::OutsideSpec(index.0))
    }

    /// The index a platform named by its number; one outside the spec is
    /// refused.
    pub fn index(&self, raw: u8) -> Result<CharacteristicIndex, BleConfigError> {
        let index = CharacteristicIndex(raw);
        self.characteristic(index).map(|_| index)
    }

    /// The index of the characteristic `uuid` (any letter case).
    pub fn index_of(&self, uuid: &str) -> Option<CharacteristicIndex> {
        self.characteristics()
            .find(|(_, characteristic)| characteristic.uuid.eq_ignore_ascii_case(uuid))
            .map(|(index, _)| index)
    }
}

/// `text` when it is a 128-bit UUID in its textual form (any letter case),
/// as Android's `UUID.fromString` and CoreBluetooth take it.
fn checked_uuid(text: &str) -> Result<String, BleConfigError> {
    let shaped = text.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && text.chars().all(|c| c == '-' || c.is_ascii_hexdigit());
    shaped
        .then(|| text.to_owned())
        .ok_or_else(|| BleConfigError::NotAUuid(text.to_owned()))
}

/// The MTU a client asks for: Bluetooth's minimum 23 up to
/// [`MAX_ATT_VALUE`]. The peripheral grants min(asked, its own).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mtu(u16);

impl Mtu {
    pub const MIN: Self = Self(23);
    pub const MAX: Self = Self(517);

    pub fn try_new(value: u16) -> Result<Self, BleConfigError> {
        (Self::MIN.0..=Self::MAX.0)
            .contains(&value)
            .then_some(Self(value))
            .ok_or(BleConfigError::MtuOutOfRange(value))
    }

    pub const fn get(self) -> u16 {
        self.0
    }
}

/// The timings and sizes the platform code keeps, passed to it with each
/// call that needs them. [`Default`] holds the values the layer was tuned
/// with on devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GattLimits {
    /// The MTU a client connection asks for: 517 covers GATT's 512-byte
    /// value; the default 23 caps a write at 20 bytes.
    pub mtu: Mtu,
    /// How long one GATT operation (a connect, a read, a write) may take.
    pub gatt_operation_timeout_ms: NonZeroU64,
    /// How long starting the advertiser may take.
    pub start_timeout_ms: NonZeroU64,
    /// Android (7+) ignores an app's sixth scan start within 30 s — logged
    /// only as `onScannerRegistered() - status=6`, no `onScanFailed`: that
    /// scan delivers nothing for its whole window. Scan starts wait for a
    /// free slot: at most this many…
    pub scan_starts_per_window: NonZeroU32,
    /// …within this window.
    pub scan_start_window_ms: NonZeroU64,
    /// A filtered sighting that saw nothing this long is checked by an
    /// unfiltered scan (Android: a dead hardware scan filter)…
    pub filter_check_after_ms: NonZeroU64,
    /// …that runs this long.
    pub filter_check_ms: NonZeroU64,
    /// A sighting scan that delivered no result this long is restarted in
    /// the other scan mode; silent through the next window too, it is
    /// reported deaf (Android).
    pub sighting_deaf_ms: NonZeroU64,
    /// A scan window ([`GattPlatform::scan_window`]) ends this long after
    /// its first advertiser instead of at its full length — the grace
    /// catches the others of the same burst; `0` runs every window to its
    /// end.
    pub scan_window_grace_ms: u64,
}

impl Default for GattLimits {
    fn default() -> Self {
        Self {
            mtu: Mtu::MAX,
            gatt_operation_timeout_ms: non_zero_ms(10_000),
            start_timeout_ms: non_zero_ms(5_000),
            scan_starts_per_window: NonZeroU32::MIN.saturating_add(4),
            scan_start_window_ms: non_zero_ms(30_000),
            filter_check_after_ms: non_zero_ms(15_000),
            filter_check_ms: non_zero_ms(5_000),
            sighting_deaf_ms: non_zero_ms(30_000),
            scan_window_grace_ms: 1_500,
        }
    }
}

/// `value` milliseconds; 0 becomes 1.
const fn non_zero_ms(value: u64) -> NonZeroU64 {
    NonZeroU64::MIN.saturating_add(value.saturating_sub(1))
}

/// A client connection the platform opened to a peer serving a spec the
/// app knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkInfo {
    pub link: LinkId,
    /// The largest value one write without response carries (MTU − 3).
    pub max_write: usize,
    /// The spec's characteristics the peer serves (an older peer may lack
    /// some).
    pub present: Vec<CharacteristicIndex>,
    /// The spec's characteristics the peer pushes as indications (the
    /// others notify).
    pub indicating: Vec<CharacteristicIndex>,
}

/// What the radio observed, reported the moment it lands (the platform event
/// registry, `platform_events`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BleEvent {
    /// A phone advertising the service the sighting scan looks for: its
    /// address — a write to it reaches that phone — and the 16-bit service
    /// UUIDs its advertisement carries, in its order. Reported again when
    /// they change.
    Seen { address: String, uuids16: Vec<u16> },
    /// The system's Bluetooth came back on — restarted after its process
    /// crashed, or switched on again: the GATT server, the advertiser and
    /// the scans of the old stack are gone; the platform dropped its
    /// handles.
    BluetoothBack,
    /// The sighting scan is deaf. Reported once per process and kind.
    ScanDeaf(ScanDeafness),
}

/// What of the sighting scan is deaf.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScanDeafness {
    /// The hardware scan filter is dead: a filtered sighting scan reported
    /// nothing for its first [`GattLimits::filter_check_after_ms`], an
    /// unfiltered one then saw the service. The platform matches in
    /// software from then on.
    Filter,
    /// The scanner delivers nothing at all: the sighting scan ran silent
    /// for [`GattLimits::sighting_deaf_ms`] while a peer's advertisement
    /// should be on the air, and a restart in the other scan mode did not
    /// bring it back.
    Scanner,
}

/// The primitives the app's transport calls (down). A call may block for
/// the radio, never while the transport holds its state.
pub trait GattPlatform: Send + Sync {
    /// Opens the GATT server `spec` describes, in place of one open before.
    fn open_server(&self, spec: &GattServerSpec) -> Result<(), BleFailure>;

    fn close_server(&self) -> Result<(), BleFailure>;

    /// Starts pushing `characteristic` to `link`: the platform calls
    /// [`GattEvents::push_next`] until it returns `None`, settling each
    /// chunk with [`GattEvents::push_done`]. A characteristic outside the
    /// open server's spec is refused (nothing is pushed).
    fn kick_push(&self, link: LinkId, characteristic: CharacteristicIndex);

    /// Connects, raises the MTU, discovers `spec`'s service and which of
    /// its characteristics the peer serves. The link's up-calls
    /// ([`GattEvents::notified`], [`GattEvents::link_down`]) name the
    /// characteristics by `spec`'s indices.
    fn connect(
        &self,
        address: &str,
        spec: &GattServerSpec,
        timeout_ms: u64,
    ) -> Result<LinkInfo, BleFailure>;

    fn read(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        timeout_ms: u64,
    ) -> Result<Vec<u8>, BleFailure>;

    /// Without response the call returns once the stack took the value
    /// (paced by the platform).
    fn write(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        value: &[u8],
        with_response: bool,
        timeout_ms: u64,
    ) -> Result<(), BleFailure>;

    /// Switches pushes of `characteristic` on; what the peer granted.
    fn subscribe(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        timeout_ms: u64,
    ) -> Result<Subscription, BleFailure>;

    fn disconnect(&self, link: LinkId);

    /// Scans for `service` for `window_ms` — or until
    /// [`GattLimits::scan_window_grace_ms`] after the first advertiser;
    /// every advertiser arrives as [`GattEvents::advert_seen`] meanwhile.
    /// The platform remembers each advertiser, so a [`Self::connect`] to
    /// its address reaches it.
    fn scan_window(&self, service: &str, window_ms: u64) -> Result<(), BleFailure>;

    /// Advertises `service` and the 16-bit service UUIDs `uuids16`, in
    /// order, in place of an advertisement before. What fits the packet is
    /// the app's to choose (legacy BLE: 31 bytes).
    fn advertise(&self, service: &str, uuids16: &[u16]) -> Result<(), BleFailure>;

    fn stop_advertising(&self) -> Result<(), BleFailure>;

    /// One continuous scan for `service`; every advertiser arrives as
    /// [`BleEvent::Seen`]. Returns at once.
    fn start_sighting(&self, service: &str) -> Result<(), BleFailure>;

    fn stop_sighting(&self) -> Result<(), BleFailure>;
}

/// The callbacks a platform delivers (up). Each returns at once. A
/// characteristic named is one of the open server's spec (server side) or
/// of the spec a connection was opened with (client side).
pub trait GattEvents: Send + Sync {
    // --- server ---
    fn connected(&self, link: LinkId);
    fn disconnected(&self, link: LinkId);
    fn mtu(&self, link: LinkId, mtu: u16);
    /// The central wrote `characteristic`'s CCCD.
    fn subscribe(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        subscription: Subscription,
    );
    /// A complete write (not a prepared one).
    fn write(&self, link: LinkId, characteristic: CharacteristicIndex, value: &[u8]);
    /// One prepared (long) write chunk at `offset`.
    fn prepare(&self, link: LinkId, characteristic: CharacteristicIndex, offset: u16, value: &[u8]);
    /// Executes (`commit`) or cancels the link's prepared writes.
    fn execute(&self, link: LinkId, commit: bool);
    /// Writes the value a read of `characteristic` (one without a fixed
    /// value, at offset 0) answers with into `out`; its length.
    fn read(&self, link: LinkId, characteristic: CharacteristicIndex, out: &mut [u8]) -> usize;
    /// Writes the next chunk of `link`'s push of `characteristic` into
    /// `out`; `None` ends the push.
    fn push_next(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        out: &mut [u8],
    ) -> Option<usize>;
    fn push_done(&self, link: LinkId, characteristic: CharacteristicIndex, result: PushResult);
    /// Bluetooth went down: every central's link is gone.
    fn bluetooth_down(&self);

    // --- client ---
    /// A value the peer pushed for `characteristic` on a link we opened.
    fn notified(&self, link: LinkId, characteristic: CharacteristicIndex, value: &[u8]);
    fn link_down(&self, link: LinkId);

    // --- scan ---
    fn advert_seen(&self, address: &str, rssi: i32, uuids16: &[u16]);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE: &str = "6E400001-B5A3-F393-E0A9-E50E24DCCA9E";
    const WRITTEN: &str = "6e400002-b5a3-f393-e0a9-e50e24dcca9e";
    const READ: &str = "6E400003-B5A3-F393-E0A9-E50E24DCCA9E";

    // Scenario: the limits the platform code was tuned with on devices are
    // the defaults — MTU 517, a GATT operation 10 s, an advertiser start
    // 5 s, 5 scan starts per 30 s, a filter check after 15 s for 5 s, a
    // sighting deaf after 30 s, a scan window ending 1.5 s after its first
    // advertiser.
    #[test]
    fn the_default_limits_are_the_tuned_values() {
        let limits = GattLimits::default();
        assert_eq!(limits.mtu.get(), 517);
        assert_eq!(usize::from(limits.mtu.get()), MAX_ATT_VALUE);
        assert_eq!(limits.gatt_operation_timeout_ms.get(), 10_000);
        assert_eq!(limits.start_timeout_ms.get(), 5_000);
        assert_eq!(limits.scan_starts_per_window.get(), 5);
        assert_eq!(limits.scan_start_window_ms.get(), 30_000);
        assert_eq!(limits.filter_check_after_ms.get(), 15_000);
        assert_eq!(limits.filter_check_ms.get(), 5_000);
        assert_eq!(limits.sighting_deaf_ms.get(), 30_000);
        assert_eq!(limits.scan_window_grace_ms, 1_500);
    }

    // Scenario: an app adds its characteristics one by one; each gets the
    // next index, and the spec lists them in that order with their
    // properties and fixed values.
    #[test]
    fn the_spec_hands_out_its_indices_in_order() {
        let (spec, written) = GattServerSpec::new(SERVICE)
            .unwrap()
            .with(
                CharacteristicSpec::new(
                    WRITTEN,
                    CharacteristicProperties::WRITE
                        | CharacteristicProperties::WRITE_WITHOUT_RESPONSE,
                )
                .unwrap(),
            )
            .unwrap();
        let (spec, fixed) = spec
            .with(CharacteristicSpec::fixed(READ, vec![7, 8]).unwrap())
            .unwrap();
        assert_eq!((written.get(), fixed.get()), (0, 1));
        let listed: Vec<_> = spec
            .characteristics()
            .map(|(index, c)| (index, c.uuid(), c.properties().bits(), c.value()))
            .collect();
        assert_eq!(
            listed,
            vec![
                (written, WRITTEN, 0x0c, None),
                (fixed, READ, 0x02, Some(&[7u8, 8][..])),
            ]
        );
        assert_eq!(spec.index_of(&WRITTEN.to_uppercase()), Some(written));
        assert_eq!(spec.service(), SERVICE);
    }

    // Scenario: a platform names a characteristic by a number past the
    // spec's end, or the app uses an index of a longer spec: refused, never
    // a characteristic of the wrong meaning.
    #[test]
    fn a_characteristic_index_outside_the_spec_is_refused() {
        let (short, _) = GattServerSpec::new(SERVICE)
            .unwrap()
            .with(CharacteristicSpec::new(WRITTEN, CharacteristicProperties::WRITE).unwrap())
            .unwrap();
        let (long, second) = short
            .clone()
            .with(CharacteristicSpec::new(READ, CharacteristicProperties::READ).unwrap())
            .unwrap();
        assert!(long.characteristic(second).is_ok());
        assert_eq!(
            short.characteristic(second),
            Err(BleConfigError::OutsideSpec(1))
        );
        assert_eq!(short.index(1), Err(BleConfigError::OutsideSpec(1)));
        assert_eq!(short.index(0).map(CharacteristicIndex::get), Ok(0));
        assert_eq!(short.index_of(READ), None);
    }

    // Scenario: a description the platform could not build is refused when
    // it is made — no UUID, a characteristic twice, a fixed value past
    // GATT's limit, an MTU outside Bluetooth's range.
    #[test]
    fn a_faulty_description_is_refused_when_made() {
        assert_eq!(
            GattServerSpec::new("nearby"),
            Err(BleConfigError::NotAUuid("nearby".into()))
        );
        assert!(GattServerSpec::new("6E400001-B5A3-F393-E0A9-E50E24DCCA9").is_err());
        assert!(GattServerSpec::new("6E400001-B5A3-F393-E0A9-E50E24DCCA9G").is_err());
        assert!(CharacteristicSpec::new("2902", CharacteristicProperties::READ).is_err());
        let (spec, _) = GattServerSpec::new(SERVICE)
            .unwrap()
            .with(CharacteristicSpec::new(WRITTEN, CharacteristicProperties::WRITE).unwrap())
            .unwrap();
        assert_eq!(
            spec.with(CharacteristicSpec::fixed(&WRITTEN.to_uppercase(), vec![]).unwrap()),
            Err(BleConfigError::DuplicateCharacteristic(
                WRITTEN.to_uppercase()
            ))
        );
        assert!(CharacteristicSpec::fixed(READ, vec![0; MAX_ATTRIBUTE_VALUE]).is_ok());
        assert_eq!(
            CharacteristicSpec::fixed(READ, vec![0; MAX_ATTRIBUTE_VALUE + 1]),
            Err(BleConfigError::ValueTooLong(MAX_ATTRIBUTE_VALUE + 1))
        );
        assert_eq!(Mtu::try_new(22), Err(BleConfigError::MtuOutOfRange(22)));
        assert_eq!(Mtu::try_new(518), Err(BleConfigError::MtuOutOfRange(518)));
        assert_eq!(Mtu::try_new(185).map(Mtu::get), Ok(185));
    }

    // Scenario: a server serves at most 256 characteristics — the 257th is
    // refused, not given an index that wraps.
    #[test]
    fn the_257th_characteristic_is_refused() {
        let spec = (0..256u32).fold(GattServerSpec::new(SERVICE).unwrap(), |spec, n| {
            let uuid = format!("{n:08x}-0000-1000-8000-00805f9b34fb");
            spec.with(CharacteristicSpec::new(&uuid, CharacteristicProperties::READ).unwrap())
                .unwrap()
                .0
        });
        assert_eq!(spec.index(255).map(CharacteristicIndex::get), Ok(255));
        let extra = CharacteristicSpec::new(READ, CharacteristicProperties::READ).unwrap();
        assert_eq!(
            spec.with(extra),
            Err(BleConfigError::TooManyCharacteristics)
        );
    }

    // Scenario: the property bits are Bluetooth's, so the platforms take
    // them as they are.
    #[test]
    fn the_properties_are_bluetooths_bits() {
        let all = CharacteristicProperties::READ
            | CharacteristicProperties::WRITE_WITHOUT_RESPONSE
            | CharacteristicProperties::WRITE
            | CharacteristicProperties::NOTIFY
            | CharacteristicProperties::INDICATE;
        assert_eq!(all.bits(), 0x3e);
        assert!(all.contains(CharacteristicProperties::INDICATE));
        assert!(!CharacteristicProperties::READ.contains(CharacteristicProperties::WRITE));
    }
}
