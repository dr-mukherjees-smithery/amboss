//! The failures Swift and Kotlin report typed (`ambossFailWith` /
//! `AmbossFailure`): the ones the domain acts on, so Rust must tell them
//! from any other. The codes are the ones `MediaLibrary.swift` and
//! `MediaLibrary.kt` throw.

use crate::MediaLibraryError;

/// The gallery access was not granted (iOS) or the OS refused it
/// (Android's `SecurityException`).
const PERMISSION_DENIED: u32 = 0;
/// No asset has the id — deleted outside the app; the message is the id
/// (iOS) or the platform's detail (Android's `FileNotFoundException`).
const NOT_FOUND: u32 = 1;
/// The original sits only in iCloud (iOS).
const ORIGINAL_IN_CLOUD: u32 = 2;
/// The request could not be read: a malformed id or payload (Android's
/// `IllegalArgumentException`).
const READ_FAILED: u32 = 3;
/// The storage is full: a save fails until the user frees space.
const NO_SPACE: u32 = 4;

/// What the typed failure `code` means; `None` for a code this side does
/// not know, which the caller reports as the call's own error.
pub fn typed_failure(code: u32, message: &str) -> Option<MediaLibraryError> {
    match code {
        PERMISSION_DENIED => Some(MediaLibraryError::PermissionDenied),
        NOT_FOUND => Some(MediaLibraryError::NotFound(message.to_string())),
        ORIGINAL_IN_CLOUD => Some(MediaLibraryError::OriginalInCloud),
        READ_FAILED => Some(MediaLibraryError::ReadFailed(message.to_string())),
        NO_SPACE => Some(MediaLibraryError::NoSpace(message.to_string())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario (decided 2026-10-15, F8): a missing asset is NotFound with
    // its id whatever read failed — the domain's tombstone trigger; each
    // other typed failure keeps its meaning, an unknown code none.
    #[test]
    fn each_typed_failure_means_what_the_platform_reports() {
        assert_eq!(
            typed_failure(NOT_FOUND, "ABC/L0/001"),
            Some(MediaLibraryError::NotFound("ABC/L0/001".to_string()))
        );
        assert_eq!(
            typed_failure(PERMISSION_DENIED, "Permission denied"),
            Some(MediaLibraryError::PermissionDenied)
        );
        assert_eq!(
            typed_failure(ORIGINAL_IN_CLOUD, "in iCloud"),
            Some(MediaLibraryError::OriginalInCloud)
        );
        assert_eq!(
            typed_failure(READ_FAILED, "Invalid media id: x"),
            Some(MediaLibraryError::ReadFailed(
                "Invalid media id: x".to_string()
            ))
        );
        assert_eq!(
            typed_failure(NO_SPACE, "No space left on device"),
            Some(MediaLibraryError::NoSpace(
                "No space left on device".to_string()
            ))
        );
        assert_eq!(typed_failure(9, "odd"), None);
    }
}
