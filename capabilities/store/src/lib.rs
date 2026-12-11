//! The store capability: the app's in-app purchases in the platform's
//! store — what the user owns, a product's price, buying and restoring. The
//! contract ([`StoreEffects`], [`ProductId`], [`Offer`], [`PurchaseOutcome`],
//! [`StoreEvent`], [`StoreError`]) and the [`platform_events`]; with feature
//! `impl`, `StoreCapability` — StoreKit 2 on iOS and Mac Catalyst, Google
//! Play Billing on Android, unavailable elsewhere — and `MockStore`.

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
mod contract;
pub use contract::*;

#[cfg(all(feature = "impl", target_os = "ios"))]
mod apple;
#[cfg(feature = "impl")]
mod mock;
pub mod platform_events;
#[cfg(feature = "impl")]
mod store;
#[cfg(all(feature = "impl", not(any(target_os = "ios", target_os = "android"))))]
mod unavailable;
#[cfg(all(feature = "impl", any(target_os = "ios", target_os = "android", test)))]
mod wire;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use mock::MockStore;
#[cfg(feature = "impl")]
pub use store::StoreCapability;
