//! The media-library capability: the contract ([`MediaLibraryEffects`] and
//! the gallery's types — assets, renditions, delete and trash outcomes;
//! [`MediaLibraryPrompts`], what the gallery asks the user through the app's
//! UI shell) and,
//! with feature `impl`, the device's photo and video gallery
//! (`MediaLibraryCapability`: Photos on iOS, MediaStore on Android) and a
//! gallery in memory (`MockMediaLibrary`, seeded by `media_fixtures`) with
//! a prompt double (`MockMediaLibraryPrompts`).

mod contract;
pub mod stored_names;
pub use contract::*;

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
#[cfg(all(feature = "impl", target_os = "ios"))]
mod apple;
#[cfg(all(feature = "impl", any(test, target_os = "ios", target_os = "android")))]
mod failure;
#[cfg(feature = "impl")]
pub mod media_fixtures;
#[cfg(feature = "impl")]
mod media_library;
#[cfg(feature = "impl")]
mod mock;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use media_library::MediaLibraryCapability;
#[cfg(feature = "impl")]
pub use mock::{
    GalleryHold, MOCK_CONVERTED_MARKER, MockMediaLibrary, MockMediaLibraryPrompts, UnreadSave,
};
