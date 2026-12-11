//! The crypto of the device the app runs on.

#[cfg(any(target_os = "ios", target_os = "android"))]
use crate::CryptoCapability;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::MockCrypto;
use amboss_device_info::AppId;

/// The crypto of the device the app runs on: the secure hardware and the
/// secret store named after the app id. Elsewhere than on a phone,
/// [`MockCrypto`].
#[cfg(any(target_os = "ios", target_os = "android"))]
pub type DefaultCrypto = CryptoCapability<
    amboss_secure_hardware::DefaultSecureHardware,
    amboss_secret_store::DefaultSecretStore,
>;

/// The crypto of the device the app runs on: the secure hardware and the
/// secret store named after the app id. Elsewhere than on a phone,
/// [`MockCrypto`].
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub type DefaultCrypto = MockCrypto;

/// [`DefaultCrypto`] for the app `app_id`.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn default_crypto(app_id: AppId) -> DefaultCrypto {
    CryptoCapability::new(
        app_id,
        amboss_secure_hardware::DefaultSecureHardware::new(app_id),
        amboss_secret_store::DefaultSecretStore::new(app_id),
    )
}

/// [`DefaultCrypto`] for the app `app_id`.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn default_crypto(app_id: AppId) -> DefaultCrypto {
    MockCrypto::new(app_id)
}
