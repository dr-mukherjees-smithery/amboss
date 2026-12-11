//! The hotspot capability: a file transport over an Android-hosted
//! `LocalOnlyHotspot` with a TCP file protocol on top, which Android and iOS
//! phones join. The contract ([`HotspotEffects`], [`HotspotCredentials`],
//! [`HotspotEvent`]) and, with feature `impl`, the platforms'
//! implementation (`HotspotCapability`), a loopback double (`MockHotspot`)
//! and the join's platform events ([`platform_events::install`]).

mod contract;
pub use contract::*;

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
#[cfg(all(feature = "impl", target_os = "ios"))]
mod apple;
// `report` is the implementations' side; the registry and `install` are the
// contract's, for an app's runtime built without `impl`.
#[cfg(feature = "impl")]
mod hotspot;
#[cfg(feature = "impl")]
mod mock_hotspot;
#[cfg_attr(not(feature = "impl"), allow(dead_code))]
pub mod platform_events;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use hotspot::HotspotCapability;
#[cfg(feature = "impl")]
pub use mock_hotspot::MockHotspot;
