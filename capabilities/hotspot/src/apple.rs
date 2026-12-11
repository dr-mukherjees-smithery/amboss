//! Join-only hotspot client (`swift/Hotspot.swift`): iOS can join an
//! Android-hosted `LocalOnlyHotspot` via `NEHotspotConfiguration` (Hotspot
//! Configuration entitlement required) and speak the host's TCP file
//! protocol — it can never host, so the host-side calls answer
//! `NotSupported` in [`crate::hotspot`] without reaching Swift.

use std::ffi::c_char;

use amboss_ffi_apple::{SwiftFailure, c_text, call, required};

use crate::HotspotError;

/// Swift's typed failure: the user said no to the system's join prompt.
const DECLINED: u32 = 0;
/// Swift's typed failure: nothing arrived within a receive's wait.
const TIMED_OUT: u32 = 1;

unsafe extern "C" {
    fn amboss_hotspot_join(
        ssid: *const c_char,
        passphrase: *const c_char,
        host_ip: *const c_char,
        port: u16,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_hotspot_leave(
        ssid: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_hotspot_abort_join(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_hotspot_client_send_file(
        host_ip: *const c_char,
        port: u16,
        sender_id: *const c_char,
        recipient_id: *const c_char,
        file_name: *const c_char,
        data: *const u8,
        data_length: usize,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_hotspot_client_receive_file(
        host_ip: *const c_char,
        port: u16,
        recipient_id: *const c_char,
        sender_id: *const c_char,
        timeout_ms: u64,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
}

/// A text for Swift; a NUL inside it is the caller's error.
fn text(value: &str) -> Result<std::ffi::CString, HotspotError> {
    c_text(value).map_err(|failure| HotspotError::ApiCall(failure.to_string()))
}

/// Joins the hotspot and returns only once the host answers over it — a
/// join iOS applied but never associated is a failure, not a session.
pub fn join(ssid: &str, passphrase: &str, host_ip: &str, port: u16) -> Result<(), HotspotError> {
    let (ssid, passphrase, host_ip) = (text(ssid)?, text(passphrase)?, text(host_ip)?);
    call(|out, out_len, err| unsafe {
        amboss_hotspot_join(
            ssid.as_ptr(),
            passphrase.as_ptr(),
            host_ip.as_ptr(),
            port,
            out,
            out_len,
            err,
        )
    })
    .map(|_| ())
    .map_err(|failure| match failure {
        SwiftFailure::Typed { code: DECLINED, .. } => HotspotError::JoinDeclined,
        other => HotspotError::JoinFailed(other.to_string()),
    })
}

pub fn leave(ssid: &str) -> Result<(), HotspotError> {
    let ssid = text(ssid)?;
    call(|out, out_len, err| unsafe { amboss_hotspot_leave(ssid.as_ptr(), out, out_len, err) })
        .map(|_| ())
        .map_err(|failure| HotspotError::JoinFailed(failure.to_string()))
}

/// Asks the running join to stop once the user answered its prompt — the
/// system's prompt cannot be withdrawn.
pub fn abort_join() -> Result<(), HotspotError> {
    call(|out, out_len, err| unsafe { amboss_hotspot_abort_join(out, out_len, err) })
        .map(|_| ())
        .map_err(|failure| HotspotError::JoinFailed(failure.to_string()))
}

pub fn client_send_file(
    host_ip: &str,
    port: u16,
    sender_id: &str,
    recipient_id: &str,
    file_name: &str,
    data: &[u8],
) -> Result<(), HotspotError> {
    let (host_ip, sender_id, recipient_id, file_name) = (
        text(host_ip)?,
        text(sender_id)?,
        text(recipient_id)?,
        text(file_name)?,
    );
    call(|out, out_len, err| unsafe {
        amboss_hotspot_client_send_file(
            host_ip.as_ptr(),
            port,
            sender_id.as_ptr(),
            recipient_id.as_ptr(),
            file_name.as_ptr(),
            data.as_ptr(),
            data.len(),
            out,
            out_len,
            err,
        )
    })
    .map(|_| ())
    .map_err(|failure| HotspotError::TransferFailed(failure.to_string()))
}

/// The framed file (sender, name, bytes) the host held for `recipient_id`
/// from `sender_id`; [`HotspotError::Timeout`] when none came within
/// `timeout_ms` — quiet, not a broken wire.
pub fn client_receive_file(
    host_ip: &str,
    port: u16,
    recipient_id: &str,
    sender_id: &str,
    timeout_ms: u64,
) -> Result<Vec<u8>, HotspotError> {
    let (host_ip, recipient_id, sender_id) =
        (text(host_ip)?, text(recipient_id)?, text(sender_id)?);
    required(call(|out, out_len, err| unsafe {
        amboss_hotspot_client_receive_file(
            host_ip.as_ptr(),
            port,
            recipient_id.as_ptr(),
            sender_id.as_ptr(),
            timeout_ms,
            out,
            out_len,
            err,
        )
    }))
    .map_err(|failure| match failure {
        SwiftFailure::Typed {
            code: TIMED_OUT, ..
        } => HotspotError::Timeout,
        other => HotspotError::TransferFailed(other.to_string()),
    })
}
