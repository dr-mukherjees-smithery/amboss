//! Compiles the Bluetooth layer's Swift (`swift/`) for Apple targets — only
//! with the implementation: the contract alone needs no Swift.

use amboss_ffi_apple_build::{BuildError, SwiftLibrary, compile};

fn main() -> Result<(), BuildError> {
    if std::env::var_os("CARGO_FEATURE_IMPL").is_none() {
        return Ok(());
    }
    compile(&SwiftLibrary {
        library: "amboss_ble_swift",
        module: "AmbossBle",
        sources: &[
            "swift/Ble.swift",
            "swift/BleGattServer.swift",
            "swift/BleGattClient.swift",
            "swift/BleAdvertiser.swift",
            "swift/BleSighting.swift",
            "swift/AmbossBleState.swift",
        ],
        frameworks: &["Foundation", "CoreBluetooth"],
        ios_frameworks: &[],
    })
}
