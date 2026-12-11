//! A target that wakes no app at a time it names (iOS, macOS, Linux, …):
//! every call says so. iOS lets a suspended app run when the system
//! chooses (a background refresh) or when an event of its own comes
//! (Bluetooth, a push) – never at the app's time.

use crate::BackgroundWakeError;

const REASON: &str = "an app is woken at a time it names on Android only";

fn not_supported() -> Result<(), BackgroundWakeError> {
    Err(BackgroundWakeError::NotSupported(REASON.to_string()))
}

pub(crate) fn wake_at(_name: &str, _at_ms: i64) -> Result<(), BackgroundWakeError> {
    not_supported()
}

pub(crate) fn cancel_wake(_name: &str) -> Result<(), BackgroundWakeError> {
    not_supported()
}
