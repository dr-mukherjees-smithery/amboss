//! The secret-store capability: the contract ([`SecretStore`],
//! [`SecretStoreError`]) and, with feature `impl`, small secrets kept on
//! this phone alone and the owner's presence, in the platform's files
//! (`DefaultSecretStore`) or in memory (`InMemorySecretStore`).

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
mod in_memory;
#[cfg(all(feature = "impl", target_os = "android"))]
pub use android::init;
#[cfg(feature = "impl")]
pub use default::DefaultSecretStore;
#[cfg(feature = "impl")]
pub use in_memory::{InMemorySecretStore, Kill};
