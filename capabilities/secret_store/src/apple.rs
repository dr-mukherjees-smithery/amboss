//! The presence check and the screen lock (`swift/SecretStore.swift`), and
//! the files of the secrets kept on this phone alone
//! (`swift/DeviceSecrets.swift`).

use std::ffi::c_char;

use amboss_ffi_apple::{SwiftFailure, c_text, call, required, yes};

unsafe extern "C" {
    fn amboss_secret_store_device_put(
        home: *const c_char,
        aside: *const c_char,
        name: *const c_char,
        bytes: *const u8,
        length: usize,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secret_store_device_get(
        home: *const c_char,
        name: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secret_store_device_delete(
        home: *const c_char,
        aside: *const c_char,
        name: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secret_store_is_device_secure(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_secret_store_require_user_presence(
        reason: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
}

/// Stores `bytes` under `name` in the folder `home` under Application
/// Support, written whole in `aside` first; out of every backup.
pub fn device_put(home: &str, aside: &str, name: &str, bytes: &[u8]) -> Result<(), SwiftFailure> {
    let (home, aside, name) = (c_text(home)?, c_text(aside)?, c_text(name)?);
    call(|out, out_len, err| unsafe {
        amboss_secret_store_device_put(
            home.as_ptr(),
            aside.as_ptr(),
            name.as_ptr(),
            bytes.as_ptr(),
            bytes.len(),
            out,
            out_len,
            err,
        )
    })?;
    Ok(())
}

/// What is stored under `name` in `home`; `None` when nothing is.
pub fn device_get(home: &str, name: &str) -> Result<Option<Vec<u8>>, SwiftFailure> {
    let (home, name) = (c_text(home)?, c_text(name)?);
    call(|out, out_len, err| unsafe {
        amboss_secret_store_device_get(home.as_ptr(), name.as_ptr(), out, out_len, err)
    })
}

/// Deletes what is stored under `name` in `home`; nothing there counts as
/// deleted.
pub fn device_delete(home: &str, aside: &str, name: &str) -> Result<(), SwiftFailure> {
    let (home, aside, name) = (c_text(home)?, c_text(aside)?, c_text(name)?);
    call(|out, out_len, err| unsafe {
        amboss_secret_store_device_delete(
            home.as_ptr(),
            aside.as_ptr(),
            name.as_ptr(),
            out,
            out_len,
            err,
        )
    })?;
    Ok(())
}

/// Whether the device has a passcode.
pub fn is_device_secure() -> Result<bool, String> {
    let answer = required(call(|out, out_len, err| unsafe {
        amboss_secret_store_is_device_secure(out, out_len, err)
    }))?;
    Ok(yes(&answer))
}

/// Asks the device owner to prove presence; `false` = declined. Blocks
/// until the user answered.
pub fn require_user_presence(reason: &str) -> Result<bool, String> {
    let reason = c_text(reason)?;
    let answer = required(call(|out, out_len, err| unsafe {
        amboss_secret_store_require_user_presence(reason.as_ptr(), out, out_len, err)
    }))?;
    Ok(yes(&answer))
}
