//! Compiles the hotspot's Swift (`swift/`) for iOS — only with the
//! implementation, and only there: the contract alone needs no Swift, and
//! the join (`NEHotspotConfiguration`) exists on iOS only.

use amboss_ffi_apple_build::{BuildError, SwiftLibrary, compile};

fn main() -> Result<(), BuildError> {
    let ios = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "ios");
    if std::env::var_os("CARGO_FEATURE_IMPL").is_none() || !ios {
        return Ok(());
    }
    compile(&SwiftLibrary {
        library: "amboss_hotspot_swift",
        module: "AmbossHotspot",
        sources: &["swift/Hotspot.swift"],
        frameworks: &["Foundation", "Network", "NetworkExtension"],
        ios_frameworks: &[],
    })
}
