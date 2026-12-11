//! Compiles the Secure Enclave's Swift (`swift/`) for Apple targets — only
//! with the implementation: the contract alone needs no Swift.

use amboss_ffi_apple_build::{BuildError, SwiftLibrary, compile};

fn main() -> Result<(), BuildError> {
    if std::env::var_os("CARGO_FEATURE_IMPL").is_none() {
        return Ok(());
    }
    compile(&SwiftLibrary {
        library: "amboss_secure_hardware_swift",
        module: "AmbossSecureHardware",
        sources: &["swift/SecureEnclave.swift", "swift/ListedTags.swift"],
        frameworks: &["Foundation", "Security"],
        ios_frameworks: &[],
    })
}
