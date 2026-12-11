use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackgroundWakeError {
    /// This platform wakes no app at a time it names (iOS, macOS, a
    /// desktop): no retry helps.
    #[error("no wake at a time on this platform: {0}")]
    NotSupported(String),
    /// The system's alarm service refused, or the call did not reach it:
    /// may pass.
    #[error("the wake was not armed: {0}")]
    Failed(String),
}

impl BackgroundWakeError {
    /// Whether the failure lasts – a job stops arming instead of trying
    /// again later.
    pub fn is_lasting(&self) -> bool {
        matches!(self, Self::NotSupported(_))
    }
}

/// What the platform observed: a wake the app armed came.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BackgroundWakeEvent {
    /// The wake `name` came – at its time or later, never before. It came
    /// once: it is armed no more. The device stays awake for the app until
    /// the app arms `name`'s next wake or cancels it, a minute at most.
    Woke { name: String },
}

/// Wakes the app at a time it names, while the device sleeps – for timed
/// work that must not wait for the user: a key renewed every hour, a
/// retry. A wake per name (the app's: any text); a wake armed again under
/// its name replaces the one before.
///
/// A wake is inexact: it comes at its time or later, as the system batches
/// its wakeups – on Android an alarm `AlarmManager.setAndAllowWhileIdle`
/// keeps (`ELAPSED_REALTIME_WAKEUP`, no permission asked), measured on a
/// phone asleep and locked up to 4.6 minutes late; in Doze an app gets at
/// most one such wake in about nine minutes. It comes as a platform event,
/// [`BackgroundWakeEvent::Woke`], to the app's sink (`platform_events`),
/// and the device is kept awake (a partial wake lock) until the app arms
/// that name's next wake or cancels it, a minute at most: arming the next
/// is how an app says its work is done.
///
/// A wake reaches a running app: the process the system stopped (or that
/// never ran since the phone started) is not brought back to life – what
/// lived only in its memory is gone with it. A reboot and a force stop
/// take every wake; a wake that comes to a process without the app's
/// native library is dropped and its hold ended at once.
///
/// Elsewhere – iOS, macOS – no app is woken at a time it names: every call
/// answers [`BackgroundWakeError::NotSupported`].
pub trait BackgroundWakeEffects {
    /// Arms the wake `name` for `at_ms` (milliseconds since the Unix epoch,
    /// on the system's clock), replacing the one armed under `name`; a time
    /// past comes as soon as the system lets it. Ends the hold of a wake of
    /// `name` that came.
    #[effect(write)]
    fn wake_at(&self, name: String, at_ms: i64) -> Result<(), BackgroundWakeError>;

    /// Takes the wake `name` back; none armed is no error. Ends the hold of
    /// a wake of `name` that came.
    #[effect(write)]
    fn cancel_wake(&self, name: String) -> Result<(), BackgroundWakeError>;
}
