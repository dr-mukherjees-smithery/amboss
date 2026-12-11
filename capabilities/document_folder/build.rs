//! Compiles the document folder's Swift (`swift/`) for Apple targets — only
//! with the implementation: the contract alone needs no Swift.

use amboss_ffi_apple_build::{BuildError, SwiftLibrary, compile};

fn main() -> Result<(), BuildError> {
    if std::env::var_os("CARGO_FEATURE_IMPL").is_none() {
        return Ok(());
    }
    compile(&SwiftLibrary {
        library: "amboss_document_folder_swift",
        module: "AmbossDocumentFolder",
        sources: &["swift/DocumentFolder.swift"],
        frameworks: &["Foundation"],
        ios_frameworks: &[],
    })
}
