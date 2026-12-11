//! Files over AWDL through Network.framework (`swift/ApplePeerWifi.swift`).

use std::ffi::c_char;

use amboss_ffi_apple::{SwiftFailure, c_text, call, required, yes};

use crate::ApplePeerWifiError;

unsafe extern "C" {
    fn amboss_apple_peer_wifi_is_available(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_apple_peer_wifi_send_file(
        service_type: *const c_char,
        own_id: *const c_char,
        peer_id: *const c_char,
        file_name: *const c_char,
        data: *const u8,
        data_length: usize,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_apple_peer_wifi_receive_file(
        service_type: *const c_char,
        own_id: *const c_char,
        timeout_ms: u64,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
}

fn api_call(failure: SwiftFailure) -> ApplePeerWifiError {
    ApplePeerWifiError::ApiCall(failure.into())
}

pub fn is_available() -> Result<bool, ApplePeerWifiError> {
    required(call(|out, out_len, err| unsafe {
        amboss_apple_peer_wifi_is_available(out, out_len, err)
    }))
    .map(|answer| yes(&answer))
    .map_err(api_call)
}

/// Sends under the Bonjour `service_type`; returns once the peer
/// acknowledged the file.
pub fn send_file(
    service_type: &str,
    own_id: &str,
    peer_id: &str,
    file_name: &str,
    data: &[u8],
) -> Result<(), ApplePeerWifiError> {
    let service_type = c_text(service_type).map_err(api_call)?;
    let own_id = c_text(own_id).map_err(api_call)?;
    let peer_id = c_text(peer_id).map_err(api_call)?;
    let file_name = c_text(file_name).map_err(api_call)?;
    call(|out, out_len, err| unsafe {
        amboss_apple_peer_wifi_send_file(
            service_type.as_ptr(),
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
    .map_err(|failure| ApplePeerWifiError::TransferFailed(failure.into()))
}

/// The framed file that arrived for `own_id` under the Bonjour
/// `service_type`; Swift answers nothing when the wait ran out — quiet, not
/// a broken wire.
pub fn receive_file(
    service_type: &str,
    own_id: &str,
    timeout_ms: u64,
) -> Result<Vec<u8>, ApplePeerWifiError> {
    let service_type = c_text(service_type).map_err(api_call)?;
    let own_id = c_text(own_id).map_err(api_call)?;
    call(|out, out_len, err| unsafe {
        amboss_apple_peer_wifi_receive_file(
            service_type.as_ptr(),
            own_id.as_ptr(),
            timeout_ms,
            out,
            out_len,
            err,
        )
    })
    .map_err(|failure| ApplePeerWifiError::TransferFailed(failure.into()))?
    .ok_or(ApplePeerWifiError::Timeout)
}
