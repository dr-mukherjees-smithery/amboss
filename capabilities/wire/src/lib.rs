//! The wire capability: the Wi-Fi wires two phones move files over —
//! Apple's peer-to-peer Wi-Fi, Wi-Fi Aware, a hosted hotspot — behind one
//! contract. An app says which wire to open, attach to, send on and close
//! ([`WireEffects`]); every wire has the same lifecycle ([`WirePhase`]),
//! reported as it happens ([`WireEvent`]); the generic ladder picks the
//! wire a pair shares ([`pick_wire`]). With feature `impl`, the device's
//! wire over the three transports (`WireCapability`, `DeviceWire`), a
//! mock of one phone's radios (`MockWire`) and the platform events
//! ([`platform_events::install`]).

mod contract;
pub use contract::*;

/// The transports' types an app names beside the wire's: what a hotspot
/// offer carries, and what each transport is configured with.
pub use amboss_apple_peer_wifi::{ApplePeerWifiConfig, apple_peer_wifi_config};
pub use amboss_hotspot::HotspotCredentials;
pub use amboss_wifi_aware::{WifiAwareConfig, wifi_aware_config};

// `report` is the implementations' side; the registry and `install` are the
// contract's, for an app's runtime built without `impl`.
#[cfg(feature = "impl")]
mod mock;
#[cfg_attr(not(feature = "impl"), allow(dead_code))]
pub mod platform_events;
#[cfg(feature = "impl")]
mod wire;
#[cfg(feature = "impl")]
pub use mock::{Calling, MockWire, ReceiveHold, WaitingReceive};
#[cfg(feature = "impl")]
pub use wire::{DeviceWire, WireCapability};
