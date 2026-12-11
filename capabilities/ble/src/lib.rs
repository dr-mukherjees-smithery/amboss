//! The generic Bluetooth LE layer: the contract — the GATT primitives a
//! platform offers ([`GattPlatform`]), the callbacks it delivers
//! ([`GattEvents`]), the server an app describes ([`GattServerSpec`]), the
//! limits the platform code keeps ([`GattLimits`]) and what the radio
//! observed ([`BleEvent`]) — and, with feature `impl`, the platforms'
//! implementations: `AndroidGatt` (the GATT server and client, advertising
//! and the scans), `AppleGatt` (advertising, the sighting scan and the
//! Bluetooth-state watch), `MockGatt`, the up-call registry (`events`) and
//! the platform event registry (`platform_events`).
//!
//! What a characteristic means — an app's protocol on top — is the app's:
//! it builds its [`GattServerSpec`] and keeps the
//! [`CharacteristicIndex`]es the spec hands out.

mod contract;
pub use contract::*;

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
#[cfg(all(feature = "impl", target_os = "ios"))]
mod apple;
#[cfg(feature = "impl")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod codes;
#[cfg(feature = "impl")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub mod events;
#[cfg(feature = "impl")]
mod mock;
#[cfg(feature = "impl")]
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
pub mod platform_events;
#[cfg(feature = "impl")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod server_layout;

#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::{AndroidGatt, init};
#[cfg(all(feature = "impl", target_os = "ios"))]
pub use apple::AppleGatt;
#[cfg(feature = "impl")]
pub use mock::{MOCK_MAX_WRITE, MockGatt, MockGattCall};

/// The log target of the layer's Rust (Kotlin logs as `amboss.ble` too).
#[cfg(feature = "impl")]
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
const LOG_TARGET: &str = "amboss.ble";
