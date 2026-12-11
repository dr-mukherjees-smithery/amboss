//! The crypto capability: a device key in the secure hardware, the
//! encryption and signatures built on it, forward-secret sessions, the
//! owner's presence and the five-word fingerprint of a key.
//! The contract is [`CryptoEffects`] and its key types; with feature
//! `fingerprint`, the pure `fingerprint` module (no `impl`: a core may
//! call it); with feature `impl`,
//! `CryptoCapability` on the secure hardware and the secret store (the
//! presence check, the screen lock), `DefaultCrypto` for the device and
//! `MockCrypto` for tests. Every derivation's label is
//! `<app id>:<purpose>:v1` (the fingerprint v2's `<app id>:fp:v2`), so two
//! apps never derive the same key from the same secret – and an app id
//! changed after a release changes every derived key and every
//! fingerprint.

mod contract;
pub use contract::*;

#[cfg(feature = "impl")]
mod capability;
#[cfg(feature = "impl")]
mod default;
#[cfg(feature = "fingerprint")]
pub mod fingerprint;
#[cfg(feature = "fingerprint")]
mod label;
#[cfg(feature = "impl")]
mod mock_crypto;

#[cfg(feature = "impl")]
pub use capability::CryptoCapability;
#[cfg(feature = "impl")]
pub use default::{DefaultCrypto, default_crypto};
#[cfg(all(feature = "fingerprint", test))]
pub(crate) use label::TEST_APP;
#[cfg(feature = "fingerprint")]
pub(crate) use label::label;
#[cfg(feature = "impl")]
pub use mock_crypto::MockCrypto;
