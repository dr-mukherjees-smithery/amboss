//! The nearby channel: a GATT service two phones exchange small frames
//! over — the one an app configures ([`NearbyConfig`]: its service and
//! characteristic UUIDs, its tag bands, its channel version). A phone
//! advertises a rank and owe tags, scans for peers and reads their
//! identity, writes frames into a peer's inbox over one link and collects
//! what the peer's outbox holds for it; a peer that connected to this
//! phone (a connector) reads or is pushed what waits in its outbox here
//! ([`NearbyEffects`]). What lands is reported as it lands
//! ([`NearbyEvent`]), a frame with the address its reply goes to
//! ([`NearbyFrame::reply_to`]). With feature `impl`, the channel on the generic
//! Bluetooth layer (`DeviceNearby`), a mock of one phone's radio
//! (`MockNearby`) and the platform events ([`platform_events::install`]).

mod contract;
pub use contract::*;

#[cfg(feature = "impl")]
mod advert;
// `report` is the implementations' side; the registry and `install` are the
// contract's, for an app's runtime built without `impl`.
#[cfg(feature = "impl")]
mod collector;
#[cfg(feature = "impl")]
mod frame;
#[cfg(feature = "impl")]
mod links;
#[cfg(feature = "impl")]
mod mock;
#[cfg(feature = "impl")]
mod nearby;
#[cfg(feature = "impl")]
mod nearby_gatt;
#[cfg(feature = "impl")]
mod outbox;
#[cfg_attr(not(feature = "impl"), allow(dead_code))]
pub mod platform_events;
#[cfg(feature = "impl")]
mod server;
#[cfg(feature = "impl")]
mod session;
#[cfg(feature = "impl")]
mod transport;

#[cfg(feature = "impl")]
pub use mock::{MockNearby, SendHold, SentFrame};
#[cfg(feature = "impl")]
pub use nearby::{DeviceNearby, DevicePlatform};
#[cfg(feature = "impl")]
pub use session::{Clock, SystemClock};
#[cfg(feature = "impl")]
pub use transport::Transport;

/// The log target of the channel's Rust.
#[cfg(feature = "impl")]
const LOG_TARGET: &str = "amboss.nearby";
