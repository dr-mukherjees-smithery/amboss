//! What only the SDK tells about the device (`swift/DeviceInfo.swift`).

use std::ffi::c_char;

use amboss_ffi_apple::{SwiftFailure, call, required};

unsafe extern "C" {
    fn amboss_device_info_name(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_device_info_app_version(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_device_info_os_version(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
}

type Entry = unsafe extern "C" fn(*mut *mut u8, *mut usize, *mut *mut c_char) -> i32;

/// One Swift answer, as text.
fn text(entry: Entry) -> Result<String, SwiftFailure> {
    // SAFETY: the entry writes only through the out-pointers `call` hands it.
    required(call(|out, out_len, err| unsafe {
        entry(out, out_len, err)
    }))
    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// The name the user gave the device.
pub fn name() -> Result<String, SwiftFailure> {
    text(amboss_device_info_name)
}

/// The app's version and build, `version (build)`.
pub fn app_version() -> Result<String, SwiftFailure> {
    text(amboss_device_info_app_version)
}

/// The OS release, `major.minor.patch`.
pub fn os_version() -> Result<String, SwiftFailure> {
    text(amboss_device_info_os_version)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    // Scenario: on a Mac the Swift answers for real — the host's name, a
    // release of three numbers, a version of the test binary's bundle
    // (which has none: `unknown (unknown)`).
    #[test]
    fn the_mac_answers_through_swift() {
        assert!(!super::name().expect("a name").is_empty());
        assert_eq!(
            super::os_version().expect("a release").split('.').count(),
            3
        );
        assert_eq!(
            super::app_version().expect("a version"),
            "unknown (unknown)"
        );
    }
}

#[cfg(all(test, target_os = "ios", target_abi = "macabi"))]
mod catalyst_tests {
    // Scenario: a Mac Catalyst build runs on a Mac, which UIKit calls an
    // iPad — the name told is the Mac's host name, never "iPad".
    #[test]
    fn a_catalyst_build_names_the_mac() {
        let name = super::name().expect("a name");
        assert!(!name.is_empty());
        assert_ne!(name, "iPad");
        assert!(!name.ends_with(".local"));
    }
}
