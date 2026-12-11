//! The platform's wakes behind the contract, chosen by the target: an
//! inexact alarm on Android ([`crate::android`]); elsewhere none
//! ([`crate::unsupported`]).

#[cfg(target_os = "android")]
use crate::android as platform;
#[cfg(not(target_os = "android"))]
use crate::unsupported as platform;
use crate::{BackgroundWakeEffects, BackgroundWakeError};

/// The platform's wakes: on Android an alarm `AlarmManager` keeps with
/// `setAndAllowWhileIdle` (`ELAPSED_REALTIME_WAKEUP`, no permission asked)
/// – a wake per name, its broadcast to the library's receiver, which keeps
/// the device awake (a partial wake lock) and reports
/// [`crate::BackgroundWakeEvent::Woke`]; the hold ends at the name's next
/// [`BackgroundWakeEffects::wake_at`] or [`BackgroundWakeEffects::cancel_wake`],
/// a minute at most. Elsewhere every call is
/// [`BackgroundWakeError::NotSupported`].
#[derive(Debug, Default, Clone, Copy)]
pub struct BackgroundWakeCapability;

impl BackgroundWakeEffects for BackgroundWakeCapability {
    fn wake_at(&self, name: String, at_ms: i64) -> Result<(), BackgroundWakeError> {
        platform::wake_at(&name, at_ms)
    }

    fn cancel_wake(&self, name: String) -> Result<(), BackgroundWakeError> {
        platform::cancel_wake(&name)
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;

    // Scenario: on a platform that wakes no app at a time (macOS here, iOS
    // alike), every call says so, as a failure that lasts – an app stops
    // arming instead of failing again.
    #[test]
    fn without_wakes_every_call_is_not_supported() {
        let not_supported = |result: Result<(), BackgroundWakeError>| {
            assert!(
                matches!(&result, Err(error @ BackgroundWakeError::NotSupported(_)) if error.is_lasting()),
                "{result:?}"
            );
        };
        not_supported(BackgroundWakeCapability.wake_at("static".into(), 0));
        not_supported(BackgroundWakeCapability.cancel_wake("static".into()));
    }
}
