//! The secret-store contract on the device the app runs on: the secrets
//! kept on this phone alone in files under `<app id>.secret_store/device`
//! (named after the app id, [`crate::stored_names`]), out of every backup and
//! replaced in one step – iOS's (`apple.rs`), Android's (`android.rs`) –,
//! and the presence check. Elsewhere — macOS, Linux, CI —
//! [`DefaultSecretStore`] keeps them in memory, like
//! [`InMemorySecretStore`], confirms presence and reports a screen lock.

#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::InMemorySecretStore;
#[cfg(target_os = "android")]
use crate::android;
#[cfg(target_os = "ios")]
use crate::apple;
#[cfg(any(target_os = "ios", target_os = "android"))]
use crate::stored_names::device_secret_name;
use crate::{SecretStore, SecretStoreError};
use amboss_device_info::AppId;

/// The platforms' typed failure of a store that cannot be read before the
/// phone's first unlock since it started.
#[cfg(any(target_os = "ios", target_os = "android", test))]
const LOCKED: i64 = 0;

/// The error of a call about the secret `name` that failed with `reason` –
/// typed `code`, where the platform typed it: [`SecretStoreError::Locked`]
/// for [`LOCKED`], else what `failed` makes.
#[cfg(any(target_os = "ios", target_os = "android", test))]
fn failure(
    name: String,
    code: Option<i64>,
    reason: String,
    failed: impl FnOnce(String, String) -> SecretStoreError,
) -> SecretStoreError {
    match code {
        Some(LOCKED) => SecretStoreError::Locked { name, reason },
        _ => failed(name, reason),
    }
}

/// A platform's failure: its typed code, where it has one, and its message.
#[cfg(target_os = "ios")]
fn told(failure: amboss_ffi_apple::SwiftFailure) -> (Option<i64>, String) {
    match failure {
        amboss_ffi_apple::SwiftFailure::Typed { code, message } => (Some(i64::from(code)), message),
        amboss_ffi_apple::SwiftFailure::Failed(message) => (None, message),
    }
}

#[cfg(target_os = "android")]
fn told(error: amboss_ffi_android::jni::JniError) -> (Option<i64>, String) {
    match error {
        amboss_ffi_android::jni::JniError::Failure { code, msg } => (Some(i64::from(code)), msg),
        other => (None, other.to_string()),
    }
}

/// Calls `platform` about the device secret `name`, where `name` is one
/// file's; an error as [`failure`] makes it, `failed` the call's own.
#[cfg(any(target_os = "ios", target_os = "android"))]
fn device_call<T, E>(
    name: String,
    failed: impl FnOnce(String, String) -> SecretStoreError,
    platform: impl FnOnce(&str) -> Result<T, E>,
    told: impl FnOnce(E) -> (Option<i64>, String),
) -> Result<T, SecretStoreError> {
    if let Err(reason) = device_secret_name(&name) {
        return Err(failed(name, reason));
    }
    platform(&name).map_err(|error| {
        let (code, reason) = told(error);
        failure(name, code, reason, failed)
    })
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn stored(name: String, reason: String) -> SecretStoreError {
    SecretStoreError::Store { name, reason }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn read(name: String, reason: String) -> SecretStoreError {
    SecretStoreError::Read { name, reason }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn deleted(name: String, reason: String) -> SecretStoreError {
    SecretStoreError::Delete { name, reason }
}

/// [`SecretStore`] of the device the app runs on.
pub struct DefaultSecretStore {
    /// The folders, under Application Support, of the secrets kept on this
    /// phone alone and of what is written before it replaces one.
    #[cfg(target_os = "ios")]
    device_dir: String,
    #[cfg(target_os = "ios")]
    device_aside_dir: String,
    /// Where a secret is written before it replaces one.
    #[cfg(target_os = "android")]
    aside_dir: String,
    /// The directory, under the no-backup files, of the secrets kept on this
    /// phone alone.
    #[cfg(target_os = "android")]
    device_dir: String,
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    memory: InMemorySecretStore,
}

impl DefaultSecretStore {
    #[cfg_attr(
        not(any(target_os = "ios", target_os = "android")),
        allow(unused_variables)
    )]
    pub fn new(app_id: AppId) -> Self {
        Self {
            #[cfg(target_os = "ios")]
            device_dir: crate::stored_names::device_dir(app_id),
            #[cfg(target_os = "ios")]
            device_aside_dir: crate::stored_names::aside_dir(app_id),
            #[cfg(target_os = "android")]
            aside_dir: crate::stored_names::aside_dir(app_id),
            #[cfg(target_os = "android")]
            device_dir: crate::stored_names::device_dir(app_id),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            memory: InMemorySecretStore::default(),
        }
    }
}

#[cfg(target_os = "ios")]
impl SecretStore for DefaultSecretStore {
    fn device_secret_put(&self, name: String, bytes: Vec<u8>) -> Result<(), SecretStoreError> {
        let (home, aside) = (&self.device_dir, &self.device_aside_dir);
        let put = |name: &str| apple::device_put(home, aside, name, &bytes);
        device_call(name, stored, put, told)
    }

    fn device_secret_get(&self, name: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        let get = |name: &str| apple::device_get(&self.device_dir, name);
        device_call(name, read, get, told)
    }

    fn device_secret_delete(&self, name: String) -> Result<(), SecretStoreError> {
        let (home, aside) = (&self.device_dir, &self.device_aside_dir);
        let delete = |name: &str| apple::device_delete(home, aside, name);
        device_call(name, deleted, delete, told)
    }

    fn require_user_presence(&self, reason: String) -> Result<bool, SecretStoreError> {
        apple::require_user_presence(&reason).map_err(SecretStoreError::UserPresence)
    }

    fn is_device_secure(&self) -> Result<bool, SecretStoreError> {
        apple::is_device_secure().map_err(SecretStoreError::Unavailable)
    }
}

#[cfg(target_os = "android")]
impl SecretStore for DefaultSecretStore {
    fn device_secret_put(&self, name: String, bytes: Vec<u8>) -> Result<(), SecretStoreError> {
        let (home, aside) = (&self.device_dir, &self.aside_dir);
        let put = |name: &str| android::device_put(home, aside, name, &bytes);
        device_call(name, stored, put, told)
    }

    fn device_secret_get(&self, name: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        let get = |name: &str| android::device_get(&self.device_dir, &self.aside_dir, name);
        device_call(name, read, get, told)
    }

    fn device_secret_delete(&self, name: String) -> Result<(), SecretStoreError> {
        let (home, aside) = (&self.device_dir, &self.aside_dir);
        let delete = |name: &str| android::device_delete(home, aside, name);
        device_call(name, deleted, delete, told)
    }

    fn require_user_presence(&self, reason: String) -> Result<bool, SecretStoreError> {
        android::require_user_presence(&reason)
            .map_err(|error| SecretStoreError::UserPresence(error.to_string()))
    }

    fn is_device_secure(&self) -> Result<bool, SecretStoreError> {
        android::is_device_secure()
            .map_err(|error| SecretStoreError::Unavailable(error.to_string()))
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
impl SecretStore for DefaultSecretStore {
    fn device_secret_put(&self, name: String, bytes: Vec<u8>) -> Result<(), SecretStoreError> {
        self.memory.device_secret_put(name, bytes)
    }

    fn device_secret_get(&self, name: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        self.memory.device_secret_get(name)
    }

    fn device_secret_delete(&self, name: String) -> Result<(), SecretStoreError> {
        self.memory.device_secret_delete(name)
    }

    fn require_user_presence(&self, reason: String) -> Result<bool, SecretStoreError> {
        self.memory.require_user_presence(reason)
    }

    fn is_device_secure(&self) -> Result<bool, SecretStoreError> {
        self.memory.is_device_secure()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: Swift and Kotlin tell a store that cannot be read before the
    // first unlock by the typed failure `LOCKED`: it is `Locked`, with the
    // secret's name; any other failure is the call's own error.
    #[test]
    fn the_typed_failure_locked_is_locked() {
        let read = |name, reason| SecretStoreError::Read { name, reason };
        let failed = |code| failure("marker".to_string(), code, "why".to_string(), read);
        assert_eq!(
            failed(Some(LOCKED)),
            SecretStoreError::Locked {
                name: "marker".to_string(),
                reason: "why".to_string()
            }
        );
        for code in [None, Some(1), Some(-1)] {
            assert_eq!(
                failed(code),
                SecretStoreError::Read {
                    name: "marker".to_string(),
                    reason: "why".to_string()
                }
            );
        }
    }
}
