//! The document-folder capability: a folder of files the app keeps its
//! documents in, read and written whole, coordinated with whatever else
//! touches them (iCloud, other apps) and watched for their changes. The
//! contract ([`DocumentFolderEffects`], [`FolderPath`], [`FolderOp`],
//! [`DocumentFolderEvent`], …) and, with feature `impl`,
//! `DocumentFolderCapability` — the platform's folder, chosen by the
//! target and the [`FolderChoice`]: on Apple platforms the iCloud
//! container's `Documents/` or the local Documents (`NSFileCoordinator`,
//! `NSFilePresenter`, `NSFileVersion`), on Android a folder the user picked
//! (Storage Access Framework) or a path — `StdDocumentFolder` (a path,
//! `std::fs`), `MockDocumentFolder` (in memory) and the [`platform_events`].

mod contract;
pub use contract::*;

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
#[cfg(all(feature = "impl", any(target_os = "ios", target_os = "macos")))]
mod apple;
#[cfg(feature = "impl")]
mod document_folder;
#[cfg(feature = "impl")]
mod mock;
pub mod platform_events;
#[cfg(feature = "impl")]
mod std_folder;
#[cfg(all(
    feature = "impl",
    any(target_os = "ios", target_os = "macos", target_os = "android", test)
))]
mod wire;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use document_folder::DocumentFolderCapability;
#[cfg(feature = "impl")]
pub use mock::{FolderHold, MockDocumentFolder};
#[cfg(feature = "impl")]
pub use std_folder::StdDocumentFolder;
