//! Compiles the store's Swift (`swift/`) for iOS — the devices, the
//! simulator and Mac Catalyst — only with the implementation, and only
//! there: the contract alone needs no Swift, and the store's purchases are
//! confirmed in a UIKit scene. macOS gets the unavailable answers of the
//! Rust side, so a host's tests and tools link no StoreKit.

use amboss_ffi_apple_build::{BuildError, SwiftLibrary, compile};

fn main() -> Result<(), BuildError> {
    let ios = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "ios");
    if std::env::var_os("CARGO_FEATURE_IMPL").is_none() || !ios {
        return Ok(());
    }
    compile(&SwiftLibrary {
        library: "amboss_store_swift",
        module: "AmbossStore",
        sources: &["swift/Store.swift"],
        frameworks: &["Foundation", "StoreKit"],
        ios_frameworks: &["UIKit"],
    })
}
