//! iOS's half of the generic Bluetooth layer (`swift/`, module `AmbossBle`):
//! the GATT server and client, the scans, advertising and the
//! Bluetooth-state watch. What the radio observed comes back through the
//! up-calls below: the server's callbacks, a client link's pushes and drop
//! and a scan window's advertisers to the app's events ([`crate::events`],
//! `amboss_ble_on_*`); the sighting scan's and the state watch's
//! observations into the platform event registry ([`crate::platform_events`],
//! `amboss_ble_report_*`).

use std::ffi::{CStr, CString, c_char};

use amboss_ffi_apple::{SwiftFailure, c_text, call, required};

use crate::{
    BleEvent, BleFailure, CharacteristicIndex, GattLimits, GattPlatform, GattServerSpec, LinkId,
    LinkInfo, Subscription, codes, events, platform_events,
};

unsafe extern "C" {
    fn amboss_ble_open_server(
        service: *const c_char,
        uuids: *const c_char,
        properties: *const u32,
        values: *const u8,
        value_lengths: *const i64,
        count: usize,
        timeout_ms: u64,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_ble_close_server(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_ble_kick_push(link: u32, characteristic: i32);
    fn amboss_ble_connect(
        address: *const c_char,
        service: *const c_char,
        uuids: *const c_char,
        count: usize,
        timeout_ms: u64,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_ble_read(
        link: u32,
        characteristic: i32,
        timeout_ms: u64,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_ble_write(
        link: u32,
        characteristic: i32,
        value: *const u8,
        length: usize,
        with_response: bool,
        timeout_ms: u64,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_ble_subscribe(
        link: u32,
        characteristic: i32,
        timeout_ms: u64,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_ble_disconnect(link: u32);
    fn amboss_ble_scan_window(
        service: *const c_char,
        window_ms: u64,
        grace_ms: u64,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_ble_start_advertising(
        service: *const c_char,
        uuids16: *const u16,
        count: usize,
        timeout_ms: u64,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_ble_stop_advertising(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_ble_start_sighting(
        service: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_ble_stop_sighting(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
}

/// The iOS Bluetooth primitives an app's transport calls: the server half,
/// the client half, advertising, the scans.
#[derive(Debug, Default, Clone, Copy)]
pub struct AppleGatt {
    limits: GattLimits,
}

impl AppleGatt {
    pub fn new(limits: GattLimits) -> Self {
        Self { limits }
    }
}

impl GattPlatform for AppleGatt {
    fn open_server(&self, spec: &GattServerSpec) -> Result<(), BleFailure> {
        let service = c_text(spec.service()).map_err(failed("openServer"))?;
        let uuids =
            c_lines(spec.characteristics().map(|(_, c)| c.uuid())).map_err(failed("openServer"))?;
        let properties: Vec<u32> = spec
            .characteristics()
            .map(|(_, c)| u32::from(c.properties().bits()))
            .collect();
        let (values, lengths): (Vec<u8>, Vec<i64>) = spec.characteristics().fold(
            (Vec::new(), Vec::new()),
            |(mut values, mut lengths), (_, c)| {
                match c.value() {
                    Some(value) => {
                        values.extend_from_slice(value);
                        lengths.push(i64::try_from(value.len()).unwrap_or(i64::MAX));
                    }
                    None => lengths.push(-1),
                }
                (values, lengths)
            },
        );
        let timeout_ms = self.limits.start_timeout_ms.get();
        call(|out, out_len, err| unsafe {
            amboss_ble_open_server(
                service.as_ptr(),
                uuids.as_ptr(),
                properties.as_ptr(),
                values.as_ptr(),
                lengths.as_ptr(),
                properties.len(),
                timeout_ms,
                out,
                out_len,
                err,
            )
        })
        .map_err(failed("openServer"))?;
        events::serve(Some(spec.clone()));
        Ok(())
    }

    fn close_server(&self) -> Result<(), BleFailure> {
        events::serve(None);
        call(|out, out_len, err| unsafe { amboss_ble_close_server(out, out_len, err) })
            .map(drop)
            .map_err(failed("closeServer"))
    }

    fn kick_push(&self, link: LinkId, characteristic: CharacteristicIndex) {
        if !events::is_served(characteristic) {
            log::warn!(
                target: crate::LOG_TARGET,
                "server: kickPush({}) of characteristic {} outside the served spec, refused",
                link.0,
                characteristic.get()
            );
            return;
        }
        unsafe { amboss_ble_kick_push(link.0, i32::from(characteristic.get())) };
    }

    fn connect(
        &self,
        address: &str,
        spec: &GattServerSpec,
        timeout_ms: u64,
    ) -> Result<LinkInfo, BleFailure> {
        let address = c_text(address).map_err(failed("connect"))?;
        let service = c_text(spec.service()).map_err(failed("connect"))?;
        let uuids =
            c_lines(spec.characteristics().map(|(_, c)| c.uuid())).map_err(failed("connect"))?;
        let count = spec.characteristics().count();
        let facts = required(call(|out, out_len, err| unsafe {
            amboss_ble_connect(
                address.as_ptr(),
                service.as_ptr(),
                uuids.as_ptr(),
                count,
                timeout_ms,
                out,
                out_len,
                err,
            )
        }))
        .map_err(failed("connect"))?;
        let info = link_info(&facts, spec).ok_or(BleFailure::Refused)?;
        events::link_opened(info.link, spec.clone());
        Ok(info)
    }

    fn read(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        timeout_ms: u64,
    ) -> Result<Vec<u8>, BleFailure> {
        required(call(|out, out_len, err| unsafe {
            amboss_ble_read(
                link.0,
                i32::from(characteristic.get()),
                timeout_ms,
                out,
                out_len,
                err,
            )
        }))
        .map_err(failed("read"))
    }

    fn write(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        value: &[u8],
        with_response: bool,
        timeout_ms: u64,
    ) -> Result<(), BleFailure> {
        call(|out, out_len, err| unsafe {
            amboss_ble_write(
                link.0,
                i32::from(characteristic.get()),
                value.as_ptr(),
                value.len(),
                with_response,
                timeout_ms,
                out,
                out_len,
                err,
            )
        })
        .map(drop)
        .map_err(failed("write"))
    }

    fn subscribe(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        timeout_ms: u64,
    ) -> Result<Subscription, BleFailure> {
        let mode = required(call(|out, out_len, err| unsafe {
            amboss_ble_subscribe(
                link.0,
                i32::from(characteristic.get()),
                timeout_ms,
                out,
                out_len,
                err,
            )
        }))
        .map_err(failed("subscribe"))?;
        Ok(codes::subscription(
            mode.first().copied().map_or(0, i32::from),
        ))
    }

    fn disconnect(&self, link: LinkId) {
        events::link_closed(link);
        unsafe { amboss_ble_disconnect(link.0) };
    }

    fn scan_window(&self, service: &str, window_ms: u64) -> Result<(), BleFailure> {
        let service = c_text(service).map_err(failed("scanWindow"))?;
        let grace_ms = self.limits.scan_window_grace_ms;
        call(|out, out_len, err| unsafe {
            amboss_ble_scan_window(service.as_ptr(), window_ms, grace_ms, out, out_len, err)
        })
        .map(drop)
        .map_err(failed("scanWindow"))
    }

    fn advertise(&self, service: &str, uuids16: &[u16]) -> Result<(), BleFailure> {
        let service = c_text(service).map_err(failed("startAdvertising"))?;
        let timeout_ms = self.limits.start_timeout_ms.get();
        call(|out, out_len, err| unsafe {
            amboss_ble_start_advertising(
                service.as_ptr(),
                uuids16.as_ptr(),
                uuids16.len(),
                timeout_ms,
                out,
                out_len,
                err,
            )
        })
        .map(drop)
        .map_err(failed("startAdvertising"))
    }

    fn stop_advertising(&self) -> Result<(), BleFailure> {
        call(|out, out_len, err| unsafe { amboss_ble_stop_advertising(out, out_len, err) })
            .map(drop)
            .map_err(failed("stopAdvertising"))
    }

    fn start_sighting(&self, service: &str) -> Result<(), BleFailure> {
        let service = c_text(service).map_err(failed("startSighting"))?;
        call(|out, out_len, err| unsafe {
            amboss_ble_start_sighting(service.as_ptr(), out, out_len, err)
        })
        .map(drop)
        .map_err(failed("startSighting"))
    }

    fn stop_sighting(&self) -> Result<(), BleFailure> {
        call(|out, out_len, err| unsafe { amboss_ble_stop_sighting(out, out_len, err) })
            .map(drop)
            .map_err(failed("stopSighting"))
    }
}

/// Texts for Swift as one newline-separated C string (a UUID holds no
/// newline).
fn c_lines<'a>(texts: impl Iterator<Item = &'a str>) -> Result<CString, SwiftFailure> {
    c_text(&texts.collect::<Vec<_>>().join("\n"))
}

/// What `amboss_ble_connect` answered — the link (u32), the MTU (u16), then
/// one present flag and one indicating flag per characteristic of `spec`,
/// in its order, big-endian — as a [`LinkInfo`]; none for an answer of
/// another shape.
fn link_info(facts: &[u8], spec: &GattServerSpec) -> Option<LinkInfo> {
    let count = spec.characteristics().count();
    let (link, rest) = facts.split_first_chunk::<4>()?;
    let (mtu, flags) = rest.split_first_chunk::<2>()?;
    if flags.len() != 2 * count {
        return None;
    }
    let (present, indicating) = flags.split_at(count);
    let flagged = |flags: &[u8]| -> Vec<CharacteristicIndex> {
        spec.characteristics()
            .zip(flags)
            .filter(|(_, flag)| **flag != 0)
            .map(|((index, _), _)| index)
            .collect()
    };
    Some(LinkInfo {
        link: LinkId(u32::from_be_bytes(*link)),
        max_write: usize::from(u16::from_be_bytes(*mtu)).saturating_sub(3),
        present: flagged(present),
        indicating: flagged(indicating),
    })
}

/// A Swift call that failed: the typed failure its code names, else a
/// refusal.
fn failed(call: &'static str) -> impl Fn(SwiftFailure) -> BleFailure {
    move |failure| {
        log::warn!(target: crate::LOG_TARGET, "{call} failed: {failure}");
        match failure {
            SwiftFailure::Typed { code, .. } => codes::failure(i64::from(code)),
            SwiftFailure::Failed(_) => BleFailure::Refused,
        }
    }
}

/// Bytes Swift hands an up-call for its duration; none for a null pointer.
///
/// # Safety
/// `value` points to `length` readable bytes, or is null.
unsafe fn borrowed<'a>(value: *const u8, length: usize) -> &'a [u8] {
    if value.is_null() {
        &[]
    } else {
        // SAFETY: the caller hands `length` readable bytes (see above).
        unsafe { std::slice::from_raw_parts(value, length) }
    }
}

/// Copies `value` into `out` (`capacity` bytes); its length as Swift reads
/// it, -1 for none.
///
/// # Safety
/// `out` points to `capacity` writable bytes.
unsafe fn answered(value: Option<Vec<u8>>, out: *mut u8, capacity: usize) -> isize {
    let Some(value) = value else {
        return -1;
    };
    let length = value.len().min(capacity);
    // SAFETY: the caller hands `capacity` writable bytes (see above).
    unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), out, length) };
    isize::try_from(length).unwrap_or(-1)
}

// The server's callbacks (`BleGattServer.swift`), each to the app's events
// with the characteristic as an index of the served spec.

#[unsafe(no_mangle)]
pub extern "C" fn amboss_ble_on_connected(link: u32) {
    events::deliver((), |events| events.connected(LinkId(link)));
}

#[unsafe(no_mangle)]
pub extern "C" fn amboss_ble_on_disconnected(link: u32) {
    events::deliver((), |events| events.disconnected(LinkId(link)));
}

#[unsafe(no_mangle)]
pub extern "C" fn amboss_ble_on_mtu(link: u32, mtu: u16) {
    events::deliver((), |events| events.mtu(LinkId(link), mtu));
}

#[unsafe(no_mangle)]
pub extern "C" fn amboss_ble_on_subscribe(link: u32, characteristic: i32, mode: i32) {
    if let Some(characteristic) = events::served(characteristic) {
        events::deliver((), |events| {
            events.subscribe(LinkId(link), characteristic, codes::subscription(mode))
        });
    }
}

/// # Safety
/// `value` points to `length` readable bytes (or is null) for the call's
/// duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_ble_on_write(
    link: u32,
    characteristic: i32,
    value: *const u8,
    length: usize,
) {
    if let Some(characteristic) = events::served(characteristic) {
        // SAFETY: as the caller promises (see above).
        let value = unsafe { borrowed(value, length) };
        events::deliver((), |events| {
            events.write(LinkId(link), characteristic, value)
        });
    }
}

/// # Safety
/// `value` points to `length` readable bytes (or is null) for the call's
/// duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_ble_on_prepare(
    link: u32,
    characteristic: i32,
    offset: u16,
    value: *const u8,
    length: usize,
) {
    if let Some(characteristic) = events::served(characteristic) {
        // SAFETY: as the caller promises (see above).
        let value = unsafe { borrowed(value, length) };
        events::deliver((), |events| {
            events.prepare(LinkId(link), characteristic, offset, value)
        });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn amboss_ble_on_execute(link: u32, commit: bool) {
    events::deliver((), |events| events.execute(LinkId(link), commit));
}

/// # Safety
/// `out` points to `capacity` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_ble_on_read(
    link: u32,
    characteristic: i32,
    out: *mut u8,
    capacity: usize,
) -> isize {
    let value = events::served(characteristic).and_then(|characteristic| {
        events::deliver(None, |events| {
            events::read_value(events, LinkId(link), characteristic)
        })
    });
    // SAFETY: as the caller promises (see above).
    unsafe { answered(value, out, capacity) }
}

/// # Safety
/// `out` points to `capacity` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_ble_on_push_next(
    link: u32,
    characteristic: i32,
    out: *mut u8,
    capacity: usize,
) -> isize {
    let chunk = events::served(characteristic).and_then(|characteristic| {
        events::deliver(None, |events| {
            events::push_value(events, LinkId(link), characteristic)
        })
    });
    // SAFETY: as the caller promises (see above).
    unsafe { answered(chunk, out, capacity) }
}

/// The stack took the pushed chunk; iOS confirms nothing per chunk.
#[unsafe(no_mangle)]
pub extern "C" fn amboss_ble_on_push_done(link: u32, characteristic: i32, queued: bool) {
    if let Some(characteristic) = events::served(characteristic) {
        let result = if queued {
            crate::PushResult::Queued
        } else {
            crate::PushResult::Unconfirmed
        };
        events::deliver((), |events| {
            events.push_done(LinkId(link), characteristic, result)
        });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn amboss_ble_on_bluetooth_down() {
    events::deliver((), |events| events.bluetooth_down());
}

// A client link's callbacks (`BleGattClient.swift`): the characteristic is
// an index of the spec the link was opened with.

/// # Safety
/// `value` points to `length` readable bytes (or is null) for the call's
/// duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_ble_on_notified(
    link: u32,
    characteristic: i32,
    value: *const u8,
    length: usize,
) {
    let link = LinkId(link);
    if let Some(characteristic) = events::opened(link, characteristic) {
        // SAFETY: as the caller promises (see above).
        let value = unsafe { borrowed(value, length) };
        events::deliver((), |events| events.notified(link, characteristic, value));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn amboss_ble_on_link_down(link: u32) {
    let link = LinkId(link);
    if !events::is_opened(link) {
        return;
    }
    events::link_closed(link);
    events::deliver((), |events| events.link_down(link));
}

/// A scan window saw a phone advertising the service at `address` (the
/// peripheral identifier), at `rssi`, with these 16-bit service UUIDs.
///
/// # Safety
/// `address` is a NUL-terminated UTF-8 string and `uuids16` points to
/// `count` readable `u16`s (or is null with a count of 0), both for the
/// call's duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_ble_on_advert_seen(
    address: *const c_char,
    rssi: i32,
    uuids16: *const u16,
    count: usize,
) {
    if address.is_null() {
        return;
    }
    // SAFETY: the caller hands a NUL-terminated string (see above).
    let Ok(address) = unsafe { CStr::from_ptr(address) }.to_str() else {
        return;
    };
    let uuids16: &[u16] = if uuids16.is_null() {
        &[]
    } else {
        // SAFETY: the caller hands `count` readable `u16`s (see above).
        unsafe { std::slice::from_raw_parts(uuids16, count) }
    };
    events::deliver((), |events| events.advert_seen(address, rssi, uuids16));
}

/// The sighting scan saw a phone advertising the service at `address` (the
/// peripheral identifier) with these 16-bit service UUIDs.
///
/// # Safety
/// `address` is a NUL-terminated UTF-8 string and `uuids16` points to
/// `count` readable `u16`s (or is null with a count of 0), both for the
/// call's duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_ble_report_seen(
    address: *const c_char,
    uuids16: *const u16,
    count: usize,
) {
    if address.is_null() {
        return;
    }
    // SAFETY: the caller hands a NUL-terminated string (see above).
    let Ok(address) = unsafe { CStr::from_ptr(address) }.to_str() else {
        return;
    };
    let uuids16 = if uuids16.is_null() {
        Vec::new()
    } else {
        // SAFETY: the caller hands `count` readable `u16`s (see above).
        unsafe { std::slice::from_raw_parts(uuids16, count) }.to_vec()
    };
    platform_events::report(BleEvent::Seen {
        address: address.to_owned(),
        uuids16,
    });
}

/// The system's Bluetooth came back on; the old stack's handles are
/// dropped.
#[unsafe(no_mangle)]
pub extern "C" fn amboss_ble_report_bluetooth_back() {
    platform_events::report(BleEvent::BluetoothBack);
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: Swift answers a connect with link 7, MTU 185, the first of
    // two characteristics present and indicating, the second absent — the
    // info says so, with 182 bytes per write; an answer of another shape is
    // none.
    #[test]
    fn a_connect_answer_becomes_the_link_info() {
        use crate::{CharacteristicProperties, CharacteristicSpec};
        let (spec, a) = GattServerSpec::new("6e400001-b5a3-f393-e0a9-e50e24dcca9e")
            .unwrap()
            .with(
                CharacteristicSpec::new(
                    "6e400002-b5a3-f393-e0a9-e50e24dcca9e",
                    CharacteristicProperties::INDICATE,
                )
                .unwrap(),
            )
            .unwrap();
        let (spec, _) = spec
            .with(
                CharacteristicSpec::new(
                    "6e400003-b5a3-f393-e0a9-e50e24dcca9e",
                    CharacteristicProperties::WRITE,
                )
                .unwrap(),
            )
            .unwrap();
        let info = link_info(&[0, 0, 0, 7, 0, 185, 1, 0, 1, 0], &spec).unwrap();
        assert_eq!(info.link, LinkId(7));
        assert_eq!(info.max_write, 182);
        assert_eq!(info.present, vec![a]);
        assert_eq!(info.indicating, vec![a]);
        assert!(link_info(&[0, 0, 0, 7, 0, 185, 1], &spec).is_none());
    }

    // Scenario: the Swift entries Rust calls and the up-calls Swift calls
    // resolve against each other when the device's test binary links — the
    // entries are only referenced, never called.
    #[test]
    fn the_swift_entries_and_the_up_calls_link() {
        let entries = [
            amboss_ble_open_server as usize,
            amboss_ble_close_server as usize,
            amboss_ble_kick_push as usize,
            amboss_ble_connect as usize,
            amboss_ble_read as usize,
            amboss_ble_write as usize,
            amboss_ble_subscribe as usize,
            amboss_ble_disconnect as usize,
            amboss_ble_scan_window as usize,
            amboss_ble_start_advertising as usize,
            amboss_ble_stop_advertising as usize,
            amboss_ble_start_sighting as usize,
            amboss_ble_stop_sighting as usize,
            amboss_ble_report_seen as usize,
            amboss_ble_report_bluetooth_back as usize,
            amboss_ble_on_connected as usize,
            amboss_ble_on_disconnected as usize,
            amboss_ble_on_mtu as usize,
            amboss_ble_on_subscribe as usize,
            amboss_ble_on_write as usize,
            amboss_ble_on_prepare as usize,
            amboss_ble_on_execute as usize,
            amboss_ble_on_read as usize,
            amboss_ble_on_push_next as usize,
            amboss_ble_on_push_done as usize,
            amboss_ble_on_bluetooth_down as usize,
            amboss_ble_on_notified as usize,
            amboss_ble_on_link_down as usize,
            amboss_ble_on_advert_seen as usize,
        ];
        assert!(
            std::hint::black_box(entries)
                .iter()
                .all(|entry| *entry != 0)
        );
    }
}
