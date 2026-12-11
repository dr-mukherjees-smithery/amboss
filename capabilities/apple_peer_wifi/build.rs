//! Compiles the Apple peer-to-peer Wi-Fi's Swift (`swift/`) for Apple
//! targets — only with the implementation: the contract alone needs no
//! Swift.

use amboss_ffi_apple_build::{BuildError, SwiftLibrary, compile};

fn main() -> Result<(), BuildError> {
    if std::env::var_os("CARGO_FEATURE_IMPL").is_none() {
        return Ok(());
    }
    compile(&SwiftLibrary {
        library: "amboss_apple_peer_wifi_swift",
        module: "AmbossApplePeerWifi",
        sources: &["swift/ApplePeerWifi.swift"],
        frameworks: &["Foundation", "Network"],
        ios_frameworks: &[],
    })
}
