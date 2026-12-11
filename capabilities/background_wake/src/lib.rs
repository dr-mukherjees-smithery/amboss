//! The background-wake capability: the app woken at a time it names while
//! the device sleeps. The contract ([`BackgroundWakeEffects`],
//! [`BackgroundWakeEvent`], [`BackgroundWakeError`]) and the
//! [`platform_events`]; with feature `impl`, `BackgroundWakeCapability` – an
//! inexact alarm on Android (`AlarmManager.setAndAllowWhileIdle`), no wake
//! elsewhere – and `MockBackgroundWake`.

mod contract;
pub use contract::*;

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
#[cfg(feature = "impl")]
mod mock;
// `report` is the implementation's side; the registry and `install` are the
// contract's, for an app's runtime built without `impl`.
#[cfg_attr(not(all(feature = "impl", target_os = "android")), allow(dead_code))]
pub mod platform_events;
#[cfg(all(feature = "impl", not(target_os = "android")))]
mod unsupported;
#[cfg(feature = "impl")]
mod wake;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use mock::MockBackgroundWake;
#[cfg(feature = "impl")]
pub use wake::BackgroundWakeCapability;
