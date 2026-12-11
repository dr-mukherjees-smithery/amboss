//! The random capability: the contract ([`RandomEffects`]) and, with feature
//! `impl`, its implementations (`SystemRandom`, `SystemRng`, `MockRandom`).

mod contract;
pub use contract::*;

#[cfg(feature = "impl")]
mod generators;
#[cfg(feature = "impl")]
pub use generators::{MockRandom, SystemRandom};
#[cfg(feature = "impl")]
mod system_rng;
#[cfg(feature = "impl")]
pub use system_rng::SystemRng;
