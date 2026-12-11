//! Compiles the Wi-Fi Aware Swift (`swift/`) for iOS devices and simulators
//! — only with the implementation: the contract alone needs no Swift. The
//! `WiFiAware` and `DeviceDiscoveryUI` frameworks exist on iOS only, so
//! macOS and Mac Catalyst get no Swift (the capability reports itself
//! unavailable there).

use amboss_ffi_apple_build::{BuildError, Platform, SwiftLibrary, compile};

fn main() -> Result<(), BuildError> {
    if std::env::var_os("CARGO_FEATURE_IMPL").is_none() {
        return Ok(());
    }
    if !matches!(
        Platform::of_target(),
        Some(Platform::IosDevice | Platform::IosSimulator)
    ) {
        return Ok(());
    }
    // `WiFiAware` and `DeviceDiscoveryUI` are imported `@_weakLinked` (iOS
    // 26 only, the app's minimum is lower): the object's autolink entries
    // link them weakly, so they are not listed here.
    compile(&SwiftLibrary {
        library: "amboss_wifi_aware_swift",
        module: "AmbossWifiAware",
        sources: &["swift/WifiAware.swift"],
        frameworks: &["Foundation", "Network"],
        ios_frameworks: &["UIKit"],
    })
}
