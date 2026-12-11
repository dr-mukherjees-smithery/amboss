//! The secure-hardware capability: the contract ([`SecureHardware`],
//! [`PublicKey`], [`KeyPassword`] and their errors) and, with feature `impl`,
//! keys by tag whose private half never leaves the chip
//! (`DefaultSecureHardware`) and real software keys in memory
//! (`SoftwareSecureHardware`).

mod contract;
pub mod stored_names;
pub use contract::*;

#[cfg(all(feature = "impl", target_os = "android"))]
mod android;
#[cfg(all(feature = "impl", target_os = "ios"))]
mod apple;
#[cfg(feature = "impl")]
mod default;
#[cfg(feature = "impl")]
mod ephemeral_keys;
#[cfg(all(feature = "impl", any(test, target_os = "ios", target_os = "android")))]
mod key_names;
#[cfg(feature = "impl")]
mod software;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use default::DefaultSecureHardware;
#[cfg(feature = "impl")]
pub use ephemeral_keys::delete_ephemeral_of;
#[cfg(feature = "impl")]
pub use software::SoftwareSecureHardware;
