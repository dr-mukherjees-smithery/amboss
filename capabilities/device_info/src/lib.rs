//! The device-info capability: the contract ([`DeviceInfoEffects`],
//! [`DeviceInfo`], [`DeviceInfoError`]) and the id the app is published
//! under ([`AppId`]), which other capabilities name their stored data
//! after; with feature `impl`, `DefaultDeviceInfo`.

mod app_id;
mod contract;
pub use app_id::*;
pub use contract::*;

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
#[cfg(all(feature = "impl", any(target_os = "ios", target_os = "macos")))]
mod apple;
#[cfg(feature = "impl")]
mod default;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use default::DefaultDeviceInfo;
