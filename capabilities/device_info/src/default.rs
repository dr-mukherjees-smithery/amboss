//! The device-info contract on the device the app runs on: the hardware
//! fields straight from the C library — Android's system properties (the
//! same `Build.*` reads), Apple's `uname` — the name, the app version and
//! the OS release from the platform SDK (`androidlib/`, `swift/`). Elsewhere
//! (Linux, CI) the name is `HOSTNAME` or `"host"` and every other field
//! `"host"`.

use crate::{DeviceInfo, DeviceInfoEffects, DeviceInfoError};

/// [`DeviceInfoEffects`] for the device the app runs on.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultDeviceInfo;

impl DeviceInfoEffects for DefaultDeviceInfo {
    fn device_info(&self) -> Result<DeviceInfo, DeviceInfoError> {
        Ok(platform_device_info())
    }
}

#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos"))]
const UNKNOWN: &str = "unknown";

#[cfg(target_os = "android")]
fn platform_device_info() -> DeviceInfo {
    let soc = system_property("ro.soc.model");
    DeviceInfo {
        name: crate::android::name().unwrap_or_else(|_| system_property("ro.product.model")),
        app_version: crate::android::app_version().unwrap_or_else(|_| UNKNOWN.to_string()),
        os: format!(
            "Android {} (SDK {})",
            system_property("ro.build.version.release"),
            system_property("ro.build.version.sdk")
        ),
        model: system_property("ro.product.model"),
        hardware: system_property("ro.hardware"),
        platform: if soc == UNKNOWN {
            system_property("ro.board.platform")
        } else {
            soc
        },
    }
}

/// One Android system property; `"unknown"` when unset.
#[cfg(target_os = "android")]
fn system_property(name: &str) -> String {
    const PROP_VALUE_MAX: usize = 92;
    let Ok(name) = std::ffi::CString::new(name) else {
        return UNKNOWN.to_string();
    };
    let mut value = [0 as libc::c_char; PROP_VALUE_MAX];
    // SAFETY: `name` is NUL-terminated, `value` holds PROP_VALUE_MAX bytes,
    // the most the call writes.
    let length = unsafe { libc::__system_property_get(name.as_ptr(), value.as_mut_ptr()) };
    if length <= 0 {
        return UNKNOWN.to_string();
    }
    // SAFETY: the call wrote a NUL-terminated string into `value`.
    unsafe { std::ffi::CStr::from_ptr(value.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn platform_device_info() -> DeviceInfo {
    let machine = uname_machine();
    let os_name = if cfg!(target_os = "ios") {
        "iOS"
    } else {
        "macOS"
    };
    DeviceInfo {
        name: crate::apple::name().unwrap_or_else(|_| UNKNOWN.to_string()),
        app_version: crate::apple::app_version().unwrap_or_else(|_| UNKNOWN.to_string()),
        os: format!(
            "{os_name} {}",
            crate::apple::os_version().unwrap_or_else(|_| UNKNOWN.to_string())
        ),
        model: machine.clone(),
        hardware: machine.clone(),
        platform: machine,
    }
}

/// The machine identifier `uname` reports (`iPhone17,2`, `arm64`).
#[cfg(any(target_os = "ios", target_os = "macos"))]
fn uname_machine() -> String {
    // SAFETY: `utsname` is plain C data; all-zero is a valid value.
    let mut names: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: `names` is a valid out-pointer for the call.
    if unsafe { libc::uname(&mut names) } != 0 {
        return UNKNOWN.to_string();
    }
    // SAFETY: `uname` filled `machine` with a NUL-terminated string.
    unsafe { std::ffi::CStr::from_ptr(names.machine.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_os = "macos")))]
fn platform_device_info() -> DeviceInfo {
    let host = || "host".to_string();
    DeviceInfo {
        name: std::env::var("HOSTNAME")
            .ok()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(host),
        app_version: host(),
        os: host(),
        model: host(),
        hardware: host(),
        platform: host(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: whatever the build runs on, every field is told — a log
    // line or a file name built from them is complete.
    #[test]
    fn every_field_is_told() {
        let info = DefaultDeviceInfo
            .device_info()
            .expect("device info never fails");
        for (field, value) in [
            ("name", &info.name),
            ("app_version", &info.app_version),
            ("os", &info.os),
            ("model", &info.model),
            ("hardware", &info.hardware),
            ("platform", &info.platform),
        ] {
            assert!(!value.trim().is_empty(), "{field} is empty");
        }
    }

    // Scenario: on a Mac the SDK answers — the OS is macOS with its release.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_tells_its_os() {
        let info = DefaultDeviceInfo
            .device_info()
            .expect("device info never fails");
        assert!(info.os.starts_with("macOS "), "{}", info.os);
    }
}
