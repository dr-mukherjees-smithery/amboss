use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecretStoreError {
    #[error("Secret store unavailable: {0}")]
    Unavailable(String),
    #[error("Failed to store secret '{name}': {reason}")]
    Store { name: String, reason: String },
    #[error("Failed to read secret '{name}': {reason}")]
    Read { name: String, reason: String },
    #[error("Failed to delete secret '{name}': {reason}")]
    Delete { name: String, reason: String },
    #[error("User presence check failed: {0}")]
    UserPresence(String),
    /// The phone is not unlocked since it started: what is stored under
    /// `name` on it alone cannot be read now, nor told absent. Nothing was
    /// put or deleted; asked again after the unlock, it answers.
    #[error("The secret '{name}' cannot be read before the first unlock: {reason}")]
    Locked { name: String, reason: String },
}

/// Small secrets kept on this phone alone, and the owner's presence.
/// Distinct from the secure hardware, whose keys never leave the chip: a
/// secret here is bytes the app reads back.
///
/// The secrets (`device_secret_*`) are in no backup and moved to no other
/// phone, so a phone restored from a backup, or a new one, does not have
/// them. A file each, readable from the first unlock since the phone
/// started: iOS under Application Support, `<app id>.secret_store/device`,
/// excluded from the backup at each save (`isExcludedFromBackup`, on the
/// folders and the file); Android under the app's no-backup files,
/// `<app id>.secret_store/device`. What a file is written to before it
/// replaces another lies beside it, `<app id>.secret_store/aside`. A name is
/// one file's (letters, digits, `.`, `_`, `-`, not begun with a dot, at most
/// 255 bytes), any other is refused.
pub trait SecretStore {
    /// Stores `bytes` under `name` on this phone alone, replacing what stood
    /// there in one step: cut short – the app killed, the phone off, the
    /// store refusing –, the old secret stands or the new one, whole; never
    /// none, never a part. An error leaves the old one or the new one: read
    /// it to know which.
    #[effect(write)]
    fn device_secret_put(&self, name: String, bytes: Vec<u8>) -> Result<(), SecretStoreError>;

    /// What is stored under `name` on this phone alone; `None` when nothing
    /// is. Before the first unlock since the phone started:
    /// [`SecretStoreError::Locked`], never `None`.
    #[effect(read)]
    fn device_secret_get(&self, name: String) -> Result<Option<Vec<u8>>, SecretStoreError>;

    /// A no-op when nothing is stored under `name` on this phone alone. Cut
    /// short, the secret stands, whole, or is gone; `Ok` says it is gone.
    #[effect(write)]
    fn device_secret_delete(&self, name: String) -> Result<(), SecretStoreError>;

    /// Asks the device owner to prove presence (biometrics, else the
    /// device passcode). `Ok(false)` = the user declined. A phone without a
    /// screen lock, or a prompt that cannot be shown, is an error, never a
    /// silent `Ok(true)`: the gate is only as strong as the lock screen.
    #[effect(action)]
    fn require_user_presence(&self, reason: String) -> Result<bool, SecretStoreError>;

    /// Whether the phone has a screen lock (a passcode, PIN, pattern or
    /// password; biometrics need one). Without it, anyone holding the phone
    /// opens everything on it.
    #[effect(read)]
    fn is_device_secure(&self) -> Result<bool, SecretStoreError>;
}
