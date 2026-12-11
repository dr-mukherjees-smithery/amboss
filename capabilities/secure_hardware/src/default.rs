//! The secure-hardware contract on the device the app runs on: keys by tag
//! whose private half never leaves the chip — the Secure Enclave on
//! iOS (`apple.rs`), the Keystore on Android (`android.rs`, with
//! its software fallback below Android 12). Elsewhere — macOS (a Secure
//! Enclave key there needs a keychain entitlement no Amboss app has yet),
//! Linux, CI — [`DefaultSecureHardware`] keeps software keys in memory, like
//! [`SoftwareSecureHardware`].

#[cfg(any(target_os = "ios", target_os = "android"))]
use crate::PublicKeyError;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::SoftwareSecureHardware;
#[cfg(target_os = "android")]
use crate::android;
#[cfg(any(target_os = "ios", target_os = "android"))]
use crate::check_tag;
#[cfg(any(target_os = "ios", target_os = "android"))]
use crate::key_names::{StoreError, delete, delete_ephemeral, in_use, replace};
use crate::{DeletedKeys, EphemeralKeyPrefix};
use crate::{KeyPassword, PublicKey, SecureHardware, SecureHardwareError};
use amboss_device_info::AppId;

/// [`SecureHardware`] of the device the app runs on.
pub struct DefaultSecureHardware {
    /// The item iOS is asked the app's own access group of.
    #[cfg(target_os = "ios")]
    access_group_probe: String,
    /// Where Android's software fallback keeps its keys
    /// ([`crate::stored_names`]).
    #[cfg(target_os = "android")]
    software_keys: String,
    #[cfg(target_os = "android")]
    software_key_wrap: String,
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    software: SoftwareSecureHardware,
}

impl DefaultSecureHardware {
    /// The app id names what is stored: the software fallback's data on
    /// Android, the access group's probe on iOS.
    #[cfg_attr(
        not(any(target_os = "ios", target_os = "android")),
        allow(unused_variables)
    )]
    pub fn new(app_id: AppId) -> Self {
        Self {
            #[cfg(target_os = "ios")]
            access_group_probe: crate::stored_names::access_group_probe(app_id),
            #[cfg(target_os = "android")]
            software_keys: crate::stored_names::software_keys(app_id),
            #[cfg(target_os = "android")]
            software_key_wrap: crate::stored_names::software_key_wrap(app_id),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            software: SoftwareSecureHardware::default(),
        }
    }
}

/// Passwords do not exist yet ([`KeyPassword`] has no values).
#[cfg(any(target_os = "ios", target_os = "android"))]
fn no_password(password: Option<KeyPassword>) {
    if let Some(password) = password {
        match password {}
    }
}

/// The platforms answer with uncompressed SEC1; Amboss speaks compressed.
#[cfg(any(target_os = "ios", target_os = "android"))]
fn public_key_from(sec1: &[u8]) -> Result<PublicKey, SecureHardwareError> {
    PublicKey::from_sec1_bytes(sec1).map_err(SecureHardwareError::from)
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn uncompressed(key: &PublicKey) -> Result<Vec<u8>, SecureHardwareError> {
    use p256::elliptic_curve::sec1::ToEncodedPoint;
    p256::PublicKey::from_sec1_bytes(key.as_bytes())
        .map(|point| point.to_encoded_point(false).as_bytes().to_vec())
        .map_err(|error| SecureHardwareError::from(PublicKeyError::NotSec1(error.to_string())))
}

#[cfg(target_os = "ios")]
mod platform {
    pub use crate::apple::{delete_key, is_available, public_key, shared_secret, sign};
}

#[cfg(any(target_os = "ios", target_os = "android"))]
impl DefaultSecureHardware {
    #[cfg(target_os = "ios")]
    fn call<T>(&self, apple: impl FnOnce() -> Result<T, StoreError>) -> Result<T, StoreError> {
        apple()
    }

    #[cfg(target_os = "android")]
    fn call<T>(
        &self,
        android: impl FnOnce(&str, &str) -> Result<T, amboss_ffi_android::jni::JniError>,
    ) -> Result<T, StoreError> {
        Ok(android(&self.software_keys, &self.software_key_wrap)?)
    }

    /// The keys a key is made and deleted among.
    #[cfg(target_os = "ios")]
    fn keys(&self) -> Result<crate::apple::OwnKeys, StoreError> {
        crate::apple::OwnKeys::of(&self.access_group_probe)
    }

    #[cfg(target_os = "android")]
    fn keys(&self) -> Result<android::PhoneKeys<'_>, StoreError> {
        Ok(android::PhoneKeys {
            keys: &self.software_keys,
            wrap: &self.software_key_wrap,
        })
    }
}

/// The Enclave agrees with the key that signs.
#[cfg(target_os = "ios")]
impl DefaultSecureHardware {
    fn agreement_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, SecureHardwareError> {
        self.get_public_key(tag, password)
    }
}

/// The Keystore below Android 12 agrees with a software key of the tag's
/// own; from 12 on with the key that signs.
#[cfg(target_os = "android")]
impl DefaultSecureHardware {
    fn agreement_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, SecureHardwareError> {
        no_password(password);
        check_tag(&tag)?;
        let found = in_use(&tag, |name| {
            self.call(|keys, wrap| android::agreement_public_key(keys, wrap, name))
        });
        match found.map_err(|why| why.about(&tag, SecureHardwareError::ApiCall))? {
            Some(sec1) => public_key_from(&sec1),
            None => Err(SecureHardwareError::KeyRetrieval {
                tag,
                reason: "no key under this tag".to_string(),
            }),
        }
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn no_key(tag: &str) -> StoreError {
    StoreError::Failed(format!("no key under the tag '{tag}'"))
}

#[cfg(any(target_os = "ios", target_os = "android"))]
impl SecureHardware for DefaultSecureHardware {
    fn get_public_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, SecureHardwareError> {
        no_password(password);
        check_tag(&tag)?;
        #[cfg(target_os = "ios")]
        let found = in_use(&tag, |name| self.call(|| platform::public_key(name)));
        #[cfg(target_os = "android")]
        let found = in_use(&tag, |name| {
            self.call(|keys, wrap| android::public_key(keys, wrap, name))
        });
        match found.map_err(|why| why.about(&tag, SecureHardwareError::ApiCall))? {
            Some(sec1) => public_key_from(&sec1),
            None => Err(SecureHardwareError::KeyRetrieval {
                tag,
                reason: "no key under this tag".to_string(),
            }),
        }
    }

    fn get_agreement_public_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, SecureHardwareError> {
        self.agreement_key(tag, password)
    }

    fn sign(
        &self,
        tag: String,
        password: Option<KeyPassword>,
        data: Vec<u8>,
    ) -> Result<Vec<u8>, SecureHardwareError> {
        no_password(password);
        check_tag(&tag)?;
        #[cfg(target_os = "ios")]
        let signed = in_use(&tag, |name| self.call(|| platform::sign(name, &data)));
        #[cfg(target_os = "android")]
        let signed = in_use(&tag, |name| {
            self.call(|keys, wrap| android::sign(keys, wrap, name, &data))
        });
        signed
            .and_then(|signed| signed.ok_or_else(|| no_key(&tag)))
            .map_err(|why| why.about(&tag, SecureHardwareError::InvalidSignature))
    }

    fn generate_key_pair(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<(), SecureHardwareError> {
        no_password(password);
        check_tag(&tag)?;
        self.keys()
            .and_then(|keys| replace(&keys, &tag))
            .map_err(|why| why.about(&tag, SecureHardwareError::KeyGeneration))
    }

    fn get_shared_secret(
        &self,
        tag: String,
        password: Option<KeyPassword>,
        peer_public_key: &PublicKey,
    ) -> Result<Vec<u8>, SecureHardwareError> {
        no_password(password);
        check_tag(&tag)?;
        let peer = uncompressed(peer_public_key)?;
        #[cfg(target_os = "ios")]
        let shared = in_use(&tag, |name| {
            self.call(|| platform::shared_secret(name, &peer))
        });
        #[cfg(target_os = "android")]
        let shared = in_use(&tag, |name| {
            self.call(|keys, wrap| android::shared_secret(keys, wrap, name, &peer))
        });
        shared
            .and_then(|shared| shared.ok_or_else(|| no_key(&tag)))
            .map_err(|why| why.about(&tag, SecureHardwareError::SharedSecretGeneration))
    }

    fn delete_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<(), SecureHardwareError> {
        no_password(password);
        check_tag(&tag)?;
        #[cfg(target_os = "ios")]
        let deleted = delete(&tag, |name| self.call(|| platform::delete_key(name)));
        #[cfg(target_os = "android")]
        let deleted = delete(&tag, |name| {
            self.call(|keys, wrap| android::delete_key(keys, wrap, name))
        });
        deleted.map_err(|why| {
            why.about(&tag, |reason| SecureHardwareError::KeyDeletion {
                tag: tag.clone(),
                reason,
            })
        })
    }

    fn delete_ephemeral_keys(
        &self,
        prefix: EphemeralKeyPrefix,
        except: Vec<String>,
    ) -> Result<DeletedKeys, SecureHardwareError> {
        let keys = self
            .keys()
            .map_err(|why| why.about(&prefix.to_string(), SecureHardwareError::ApiCall))?;
        delete_ephemeral(&keys, prefix, &except)
    }

    fn is_secure_hardware_available(&self) -> Result<bool, SecureHardwareError> {
        #[cfg(target_os = "ios")]
        let available = self.call(platform::is_available);
        #[cfg(target_os = "android")]
        let available = self.call(android::is_hardware_backed);
        available.map_err(|why| SecureHardwareError::ApiCall(why.to_string()))
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
impl SecureHardware for DefaultSecureHardware {
    fn get_public_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, SecureHardwareError> {
        self.software.get_public_key(tag, password)
    }

    fn get_agreement_public_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, SecureHardwareError> {
        self.software.get_agreement_public_key(tag, password)
    }

    fn sign(
        &self,
        tag: String,
        password: Option<KeyPassword>,
        data: Vec<u8>,
    ) -> Result<Vec<u8>, SecureHardwareError> {
        self.software.sign(tag, password, data)
    }

    fn generate_key_pair(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<(), SecureHardwareError> {
        self.software.generate_key_pair(tag, password)
    }

    fn get_shared_secret(
        &self,
        tag: String,
        password: Option<KeyPassword>,
        peer_public_key: &PublicKey,
    ) -> Result<Vec<u8>, SecureHardwareError> {
        self.software
            .get_shared_secret(tag, password, peer_public_key)
    }

    fn delete_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<(), SecureHardwareError> {
        self.software.delete_key(tag, password)
    }

    fn delete_ephemeral_keys(
        &self,
        prefix: EphemeralKeyPrefix,
        except: Vec<String>,
    ) -> Result<DeletedKeys, SecureHardwareError> {
        self.software.delete_ephemeral_keys(prefix, except)
    }

    fn is_secure_hardware_available(&self) -> Result<bool, SecureHardwareError> {
        Ok(false)
    }
}
