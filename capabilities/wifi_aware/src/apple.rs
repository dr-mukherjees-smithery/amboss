//! The iOS 26 Wi-Fi Aware wire (`swift/WifiAware.swift`). Every call names
//! the service it publishes and subscribes to; the app declares it in its
//! `Info.plist` (`WiFiAwareServices`).

use std::ffi::{CString, c_char};

use amboss_ffi_apple::{SwiftFailure, c_text, call, required, yes};

use crate::WifiAwareError;

unsafe extern "C" {
    fn amboss_wifi_aware_is_available(
        service: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_wifi_aware_send_file(
        service: *const c_char,
        own_id: *const c_char,
        peer_id: *const c_char,
        file_name: *const c_char,
        data: *const u8,
        data_length: usize,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_wifi_aware_receive_file(
        service: *const c_char,
        own_id: *const c_char,
        timeout_ms: u64,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_wifi_aware_present_pairing(
        service: *const c_char,
        find: bool,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
}

/// The typed failure `WifiAware.swift` answers when a receive's wait ran
/// out (`ambossFailWith(0, …)`).
const RECEIVE_TIMED_OUT: u32 = 0;

fn text(value: &str) -> Result<CString, WifiAwareError> {
    c_text(value).map_err(|failure| WifiAwareError::ApiCall(failure.to_string()))
}

/// Whether the radio is there, the service declared and some device paired.
pub fn is_available(service: &str) -> Result<bool, WifiAwareError> {
    let service = text(service)?;
    required(call(|out, out_len, err| unsafe {
        amboss_wifi_aware_is_available(service.as_ptr(), out, out_len, err)
    }))
    .map(|answer| yes(&answer))
    .map_err(|failure| WifiAwareError::ApiCall(failure.to_string()))
}

/// Delivers one file to the paired phone that is `peer_id`; returns once it
/// acknowledged it.
pub fn send_file(
    service: &str,
    own_id: &str,
    peer_id: &str,
    file_name: &str,
    data: &[u8],
) -> Result<(), WifiAwareError> {
    let (service, own_id, peer_id, file_name) = (
        text(service)?,
        text(own_id)?,
        text(peer_id)?,
        text(file_name)?,
    );
    call(|out, out_len, err| unsafe {
        amboss_wifi_aware_send_file(
            service.as_ptr(),
            own_id.as_ptr(),
            peer_id.as_ptr(),
            file_name.as_ptr(),
            data.as_ptr(),
            data.len(),
            out,
            out_len,
            err,
        )
    })
    .map(|_| ())
    .map_err(|failure| WifiAwareError::TransferFailed(failure.to_string()))
}

/// The oldest file that arrived for `own_id`, framed `[sender][fileName]
/// [data]`; [`WifiAwareError::Timeout`] when none came within `timeout_ms`.
pub fn receive_file(
    service: &str,
    own_id: &str,
    timeout_ms: u64,
) -> Result<Vec<u8>, WifiAwareError> {
    let (service, own_id) = (text(service)?, text(own_id)?);
    required(call(|out, out_len, err| unsafe {
        amboss_wifi_aware_receive_file(
            service.as_ptr(),
            own_id.as_ptr(),
            timeout_ms,
            out,
            out_len,
            err,
        )
    }))
    .map_err(|failure| match failure {
        SwiftFailure::Typed {
            code: RECEIVE_TIMED_OUT,
            ..
        } => WifiAwareError::Timeout,
        other => WifiAwareError::TransferFailed(other.to_string()),
    })
}

/// Shows the system's Wi-Fi Aware pairing (DeviceDiscoveryUI) for
/// `service`: `find` picks a nearby phone to pair with, else this phone
/// waits to be found. Pairing is the user's act; the wire reaches only
/// paired phones.
pub fn present_pairing(service: &str, find: bool) -> Result<(), WifiAwareError> {
    let service = text(service)?;
    call(|out, out_len, err| unsafe {
        amboss_wifi_aware_present_pairing(service.as_ptr(), find, out, out_len, err)
    })
    .map(|_| ())
    .map_err(|failure| WifiAwareError::NotAvailable(failure.to_string()))
}
