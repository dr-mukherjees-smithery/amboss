//! The clock capability: the contract ([`ClockEffects`]) and, with feature
//! `impl`, its implementations (`SystemClock`, `MockClock`).

mod contract;
pub use contract::*;

#[cfg(feature = "impl")]
mod clocks;
#[cfg(feature = "impl")]
pub use clocks::{MockClock, SystemClock, UtcOffsetRule};
