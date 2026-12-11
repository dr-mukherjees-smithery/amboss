//! Compiles the media library's Swift (`swift/`) for iOS — only with the
//! implementation, and only there: the contract alone needs no Swift, and
//! the gallery code (Photos with UIKit's pickers) exists on iOS only; macOS
//! gets the unsupported answers of the Rust side.

use amboss_ffi_apple_build::{BuildError, SwiftLibrary, compile};

fn main() -> Result<(), BuildError> {
    let ios = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "ios");
    if std::env::var_os("CARGO_FEATURE_IMPL").is_none() || !ios {
        return Ok(());
    }
    compile(&SwiftLibrary {
        library: "amboss_media_library_swift",
        module: "AmbossMediaLibrary",
        sources: &["swift/MediaLibrary.swift", "swift/SavedAnswer.swift"],
        frameworks: &[
            "AVFoundation",
            "CoreGraphics",
            "CoreMedia",
            "Foundation",
            "ImageIO",
            "Photos",
            "UniformTypeIdentifiers",
        ],
        ios_frameworks: &["PhotosUI", "UIKit"],
    })
}
