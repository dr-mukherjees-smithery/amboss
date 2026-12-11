//! Compiles the text recognition's Swift (`swift/`) for Apple targets — only
//! with the implementation: the contract alone needs no Swift.

use amboss_ffi_apple_build::{BuildError, SwiftLibrary, compile};

fn main() -> Result<(), BuildError> {
    if std::env::var_os("CARGO_FEATURE_IMPL").is_none() {
        return Ok(());
    }
    compile(&SwiftLibrary {
        library: "amboss_text_recognition_swift",
        module: "AmbossTextRecognition",
        sources: &["swift/TextRecognition.swift"],
        frameworks: &["Foundation", "CoreGraphics", "Vision"],
        ios_frameworks: &[],
    })
}
