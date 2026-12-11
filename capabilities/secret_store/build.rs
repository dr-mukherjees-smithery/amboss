//! Compiles the secret store's Swift (`swift/`) for Apple targets — only
//! with the implementation: the contract alone needs no Swift.

use amboss_ffi_apple_build::{BuildError, SwiftLibrary, compile};

fn main() -> Result<(), BuildError> {
    if std::env::var_os("CARGO_FEATURE_IMPL").is_none() {
        return Ok(());
    }
    compile(&SwiftLibrary {
        library: "amboss_secret_store_swift",
        module: "AmbossSecretStore",
        sources: &["swift/SecretStore.swift", "swift/DeviceSecrets.swift"],
        frameworks: &["Foundation", "LocalAuthentication"],
        ios_frameworks: &[],
    })
}
