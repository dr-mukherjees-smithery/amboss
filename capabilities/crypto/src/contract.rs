//! Crypto: a device key in the secure hardware, the
//! encryption and signatures built on it, forward-secret sessions, the
//! owner's presence and the five-word fingerprint of a key. The
//! derivations' labels are the app's id, so two apps never share one.

use amboss_generator::{capability, effect};
use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;

use amboss_secret_store::SecretStoreError;
use amboss_secure_hardware::{PublicKeyError, SecureHardwareError};
// In scope here for the generated effect wrappers, which import this
// module by glob.
pub use amboss_secure_hardware::{DeletedKeys, EphemeralKeyPrefix};
pub use amboss_secure_hardware::{KeyPassword, PublicKey};

/// A list of words of the wrong length.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum WordCountError {
    #[error("a fingerprint has {FINGERPRINT_WORDS} words, got {got}")]
    Fingerprint { got: usize },
}

/// A device's key in the secure hardware: it signs and seals what the
/// device sends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceKey(pub PublicKey);

impl fmt::Display for DeviceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FingerprintDigest(pub [u8; 10]);

/// What the fingerprint v2's Argon2id costs: the memory in KiB, the passes
/// over it, the lanes. The words change with it, so both phones must use the
/// same – the app's, like its id. Only what Argon2 takes is a cost
/// ([`Self::try_new`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FingerprintCost {
    memory_kib: u32,
    passes: u32,
    lanes: u32,
}

/// A cost Argon2 does not take, or what it refused.
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FingerprintCostError {
    #[error("Argon2 takes 1 to 16,777,215 lanes, got {0}")]
    Lanes(u32),
    #[error("Argon2 takes a pass at least")]
    NoPass,
    #[error("Argon2 takes 8 KiB of memory per lane at least: {memory_kib} KiB for {lanes} lanes")]
    TooLittleMemory { memory_kib: u32, lanes: u32 },
    #[error("Argon2 refused: {0}")]
    Refused(String),
}

impl FingerprintCost {
    /// Until the cost is measured on the slowest phone: 64 MiB, three
    /// passes, one lane – 0.08 s on an Apple M-series Mac (OpenSSL), a
    /// second on a phone ten times slower.
    pub const UNMEASURED: Self = Self {
        memory_kib: 64 * 1024,
        passes: 3,
        lanes: 1,
    };

    /// The most lanes Argon2 takes.
    const MAX_LANES: u32 = 0xFF_FFFF;

    pub const fn try_new(
        memory_kib: u32,
        passes: u32,
        lanes: u32,
    ) -> Result<Self, FingerprintCostError> {
        if lanes == 0 || lanes > Self::MAX_LANES {
            return Err(FingerprintCostError::Lanes(lanes));
        }
        if passes == 0 {
            return Err(FingerprintCostError::NoPass);
        }
        if memory_kib < 8 * lanes {
            return Err(FingerprintCostError::TooLittleMemory { memory_kib, lanes });
        }
        Ok(Self {
            memory_kib,
            passes,
            lanes,
        })
    }

    pub const fn memory_kib(&self) -> u32 {
        self.memory_kib
    }

    pub const fn passes(&self) -> u32 {
        self.passes
    }

    pub const fn lanes(&self) -> u32 {
        self.lanes
    }
}

pub const FINGERPRINT_WORDS: usize = 5;

/// The five words a person types to verify a key remotely.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub words: Vec<String>,
}

impl Fingerprint {
    pub fn from_words(words: [String; FINGERPRINT_WORDS]) -> Self {
        Self {
            words: words.to_vec(),
        }
    }

    pub fn try_new(words: Vec<String>) -> Result<Self, WordCountError> {
        if words.len() != FINGERPRINT_WORDS {
            return Err(WordCountError::Fingerprint { got: words.len() });
        }
        Ok(Self { words })
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CryptoEffectsError {
    #[error("Failed to generate keypair: {0}")]
    KeyGeneration(String),
    #[error("Failed to derive shared secret: {0}")]
    SharedSecretGeneration(String),
    #[error("Failed to retrieve key '{tag}': {reason}")]
    KeyRetrieval { tag: String, reason: String },
    /// The phone is not unlocked since it started: the key under `tag` cannot
    /// be read, nor told missing; nothing was made. Ask again after the unlock
    /// (`SecureHardwareError::Locked`).
    #[error("The key store is locked, '{tag}' cannot be read: {reason}")]
    Locked { tag: String, reason: String },
    #[error("Failed to delete key '{tag}': {reason}")]
    KeyDeletion { tag: String, reason: String },
    #[error("The public key has the wrong format: {reason}")]
    KeyWrongFormat { reason: String },
    #[error("Tag '{tag}' has an invalid format: {reason}")]
    TagWrongFormat { tag: String, reason: String },
    #[error("Invalid signature: {0}")]
    InvalidSignature(String),
    #[error("Encryption failed: {0}")]
    EncryptionFailed(String),
    #[error("Decryption failed: {0}")]
    DecryptionFailed(String),
    #[error("Decryption failed because the ciphertext is invalid: {0}")]
    DecryptionFailedInvalidCiphertext(String),
    #[error("Decryption failed because the ciphertext is too short: {0}")]
    DecryptionFailedCiphertextTooShort(String),
    #[error("Verification failed: {0}")]
    VerificationError(String),
    #[error("Underlying API call failed: {0}")]
    ApiCall(String),
    #[error("Secret store failed: {0}")]
    SecretStore(String),
    #[error("The fingerprint's cost: {0}")]
    FingerprintCost(FingerprintCostError),
}

impl From<FingerprintCostError> for CryptoEffectsError {
    fn from(error: FingerprintCostError) -> Self {
        Self::FingerprintCost(error)
    }
}

impl From<SecretStoreError> for CryptoEffectsError {
    fn from(error: SecretStoreError) -> Self {
        Self::SecretStore(error.to_string())
    }
}

impl From<SecureHardwareError> for CryptoEffectsError {
    fn from(error: SecureHardwareError) -> Self {
        match error {
            SecureHardwareError::KeyGeneration(reason) => Self::KeyGeneration(reason),
            SecureHardwareError::SharedSecretGeneration(reason) => {
                Self::SharedSecretGeneration(reason)
            }
            SecureHardwareError::KeyRetrieval { tag, reason } => Self::KeyRetrieval { tag, reason },
            SecureHardwareError::Locked { tag, reason } => Self::Locked { tag, reason },
            SecureHardwareError::KeyDeletion { tag, reason } => Self::KeyDeletion { tag, reason },
            SecureHardwareError::KeyWrongFormat { reason } => Self::KeyWrongFormat { reason },
            SecureHardwareError::TagWrongFormat { tag, reason } => {
                Self::TagWrongFormat { tag, reason }
            }
            SecureHardwareError::InvalidSignature(reason) => Self::InvalidSignature(reason),
            SecureHardwareError::ApiCall(reason) => Self::ApiCall(reason),
        }
    }
}

impl From<PublicKeyError> for CryptoEffectsError {
    fn from(error: PublicKeyError) -> Self {
        Self::KeyWrongFormat {
            reason: error.to_string(),
        }
    }
}

/// Where a device's PRIVATE key lives — whether it can ever be
/// exfiltrated. `Hardware` (Secure Enclave / StrongBox / TEE) keys are
/// non-exportable: theft takes a lab-grade chip attack. `Software` keys
/// (the Android < 12 Keystore fallback) can be extracted by root or
/// malware. Claimed by the device itself; what a peer trusts the claim for
/// is the app's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyTier {
    Hardware,
    Software,
}

/// One half of the forward-secrecy handshake: a fresh ephemeral P-256
/// public key plus the sender's STATIC identity key's signature over the
/// handshake transcript. The static key only authenticates — it never
/// enters the encryption key derivation, so a later theft of it cannot
/// open recorded traffic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsHandshake {
    pub ephemeral_public_key: PublicKey,
    pub signature_der: Vec<u8>,
}

/// Where the local side stands as INITIATOR of a forward-secret session
/// towards one peer (the sending direction; receiving is keyed by the
/// peer's own initiated session).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsSendSessionState {
    /// No session and no handshake in flight — a send must initiate first.
    None,
    /// Init sent, accept not yet processed — re-send the same init rather
    /// than starting over.
    Pending,
    /// Handshake complete — `fs_session_encrypt` works.
    Established,
}

#[capability]
pub trait CryptoEffects {
    #[effect(inline)]
    fn get_or_create_public_key(
        &mut self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, CryptoEffectsError>;

    #[effect(inline)]
    fn derive_shared_secret(
        &mut self,
        tag: String,
        peer_public_key: PublicKey,
    ) -> Result<Vec<u8>, CryptoEffectsError>;

    #[effect(inline)]
    fn encrypt(
        &mut self,
        tag: String,
        password: Option<KeyPassword>,
        peer_public_key: PublicKey,
        plaintext: Vec<u8>,
    ) -> Result<String, CryptoEffectsError>;

    #[effect(inline)]
    fn decrypt(
        &mut self,
        tag: String,
        password: Option<KeyPassword>,
        peer_public_key: PublicKey,
        ciphertext_nounce_b64: String,
    ) -> Result<Vec<u8>, CryptoEffectsError>;

    #[effect(inline)]
    fn sign(&mut self, tag: String, payload: Vec<u8>) -> Result<Vec<u8>, CryptoEffectsError>;

    #[effect(inline)]
    fn verify(
        &mut self,
        payload: Vec<u8>,
        signer_public_key: PublicKey,
        signature_der: Vec<u8>,
    ) -> Result<bool, CryptoEffectsError>;

    /// Inline: the app's own key store on the device, one local call – as
    /// [`Self::get_or_create_public_key`] makes a key in it.
    #[effect(inline)]
    fn delete_key(
        &mut self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<(), CryptoEffectsError>;

    /// Deletes the app's throwaway keys – those of earlier runs, whose names
    /// nobody kept –: every key whose tag begins with `prefix`, but those
    /// `except` names, the one in use. Keys under any other name – the
    /// device's before all – are out of its reach, and so are another app's.
    /// 32 at most; the answer says how many are left for the next call.
    ///
    /// # Errors
    /// What the key store said of the first key it refused to delete: the
    /// others are deleted all the same.
    ///
    /// Inline, as [`Self::delete_key`]: the app's own key store on the
    /// device, a list and a local call per key.
    #[effect(inline)]
    fn delete_ephemeral_keys(
        &mut self,
        prefix: EphemeralKeyPrefix,
        except: Vec<String>,
    ) -> Result<DeletedKeys, CryptoEffectsError>;

    #[effect(inline)]
    fn is_secure_hardware_available(&mut self) -> Result<bool, CryptoEffectsError>;

    // --- Forward-secret sessions (ephemeral-ephemeral ECDH, statics sign) ---
    //
    // Sessions are DIRECTIONAL and IN-MEMORY ONLY: the initiator encrypts,
    // the acceptor decrypts; the reverse direction is the peer's own
    // initiated session. Nothing here is ever persisted — process death
    // discards every session, and the caller re-handshakes.

    /// Start (or resume the pending) handshake towards `peer_public_key`:
    /// generates an ephemeral key pair, keeps the secret half in memory,
    /// and returns the init half — the ephemeral public key signed by the
    /// static identity key under `tag`. Idempotent while pending: repeats
    /// return the SAME ephemeral so retries converge on one session.
    #[effect(inline)]
    fn begin_fs_session(
        &mut self,
        tag: String,
        peer_public_key: PublicKey,
    ) -> Result<FsHandshake, CryptoEffectsError>;

    /// Accept a peer's init: verifies its signature against
    /// `peer_public_key` (the initiator's static key), derives the session
    /// key from the two ephemerals, stores the RECEIVING session, and
    /// returns the accept half to send back. Idempotent per initiator
    /// ephemeral: a re-sent init gets an accept for the SAME session.
    ///
    /// # Errors
    /// `VerificationError` when the init signature does not verify.
    #[effect(inline)]
    fn accept_fs_session(
        &mut self,
        tag: String,
        peer_public_key: PublicKey,
        init: FsHandshake,
    ) -> Result<FsHandshake, CryptoEffectsError>;

    /// Complete the initiated handshake with the peer's accept: verifies
    /// its signature against `peer_public_key` (the acceptor's static key)
    /// and the pending ephemeral, derives the session key, and establishes
    /// the SENDING session. A stale accept (wrong ephemeral) errors and
    /// leaves the pending handshake untouched.
    ///
    /// # Errors
    /// `VerificationError` on signature/ephemeral mismatch;
    /// `SharedSecretGeneration` when no handshake is pending.
    #[effect(inline)]
    fn complete_fs_session(
        &mut self,
        tag: String,
        peer_public_key: PublicKey,
        accept: FsHandshake,
    ) -> Result<(), CryptoEffectsError>;

    /// Where the SENDING session towards `peer_public_key` stands.
    #[effect(inline)]
    fn fs_send_session_state(
        &mut self,
        peer_public_key: PublicKey,
    ) -> Result<FsSendSessionState, CryptoEffectsError>;

    /// Drops the SENDING session towards `peer_public_key` (pending or
    /// established) — the next send re-handshakes. Receiving sessions are
    /// only ever replaced by a peer's fresh init.
    #[effect(inline)]
    fn end_fs_send_session(&mut self, peer_public_key: PublicKey)
    -> Result<(), CryptoEffectsError>;

    /// Encrypt under the established SENDING session with
    /// `peer_public_key`: `nonce(12b) || AES-256-GCM ciphertext`, raw bytes
    /// (for frames of bytes, no base64).
    ///
    /// # Errors
    /// `EncryptionFailed` when no established sending session exists.
    #[effect(inline)]
    fn fs_session_encrypt(
        &mut self,
        peer_public_key: PublicKey,
        plaintext: Vec<u8>,
    ) -> Result<Vec<u8>, CryptoEffectsError>;

    /// Decrypt under the RECEIVING session initiated by
    /// `sender_public_key`.
    ///
    /// # Errors
    /// `DecryptionFailed` when no receiving session exists for the sender
    /// or the ciphertext fails its AEAD check (stale session).
    #[effect(inline)]
    fn fs_session_decrypt(
        &mut self,
        sender_public_key: PublicKey,
        ciphertext_nonce: Vec<u8>,
    ) -> Result<Vec<u8>, CryptoEffectsError>;

    /// The ten-byte fingerprint v2 of a key – Argon2id of it at `cost`, which
    /// both phones name alike –, compared for collisions in the domain; its
    /// five words are `fingerprint::words_of` it. Slow by design, about a
    /// second on a slow phone: a read, run off the models' locks, and its
    /// answer kept.
    #[effect(read)]
    fn fingerprint_v2(
        &mut self,
        key: PublicKey,
        cost: FingerprintCost,
    ) -> Result<FingerprintDigest, CryptoEffectsError>;

    /// Asks the device owner to prove presence (biometrics, else the device
    /// passcode) and, confirmed, opens a short window
    /// ([`Self::user_presence_confirmed`]). Blocks until the owner answers —
    /// a follow-up effect, never a call inside a command. `Ok(false)` = the
    /// owner declined.
    #[effect(action)]
    fn confirm_user_presence(&mut self, reason: String) -> Result<bool, CryptoEffectsError>;

    /// Whether a presence window is open
    /// ([`CryptoEffects::confirm_user_presence`]): the owner confirmed it a
    /// moment ago — fast.
    #[effect(inline)]
    fn user_presence_confirmed(&mut self) -> Result<bool, CryptoEffectsError>;

    /// Whether the phone has a screen lock — the presence check is only as
    /// strong as it, and an app may refuse to run without one.
    /// Inline: one local lookup of the OS, no dialog.
    #[effect(inline)]
    fn is_device_secure(&mut self) -> Result<bool, CryptoEffectsError>;
}

/// Fixed P-256 points for tests and fixtures: `ALICE_PK` is the curve's
/// base point, `BOB_PK` its negation, `DAVE_PK` another point. No secret is
/// known for them; a mock can key a test persona on them.
pub mod test_keys {
    pub const ALICE_PK: [u8; 33] = [
        0x02, 0x6B, 0x17, 0xD1, 0xF2, 0xE1, 0x2C, 0x42, 0x47, 0xF8, 0xBC, 0xE6, 0xE5, 0x63, 0xA4,
        0x40, 0xF2, 0x77, 0x03, 0x7D, 0x81, 0x2D, 0xEB, 0x33, 0xA0, 0xF4, 0xA1, 0x39, 0x45, 0xD8,
        0x98, 0xC2, 0x96,
    ];

    pub const BOB_PK: [u8; 33] = [
        0x03, 0x6B, 0x17, 0xD1, 0xF2, 0xE1, 0x2C, 0x42, 0x47, 0xF8, 0xBC, 0xE6, 0xE5, 0x63, 0xA4,
        0x40, 0xF2, 0x77, 0x03, 0x7D, 0x81, 0x2D, 0xEB, 0x33, 0xA0, 0xF4, 0xA1, 0x39, 0x45, 0xD8,
        0x98, 0xC2, 0x96,
    ];

    pub const DAVE_PK: [u8; 33] = [
        0x02, 0x8B, 0x9C, 0xB5, 0x12, 0x0F, 0xA4, 0x6E, 0xC1, 0x8F, 0x0C, 0x87, 0x8B, 0x8C, 0xCE,
        0x1F, 0xB1, 0xB3, 0x6E, 0xE3, 0xF3, 0x8E, 0x4C, 0xE6, 0xD3, 0xB5, 0xC1, 0x8F, 0xE3, 0x28,
        0x9E, 0x7A, 0x7C,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("w{i}")).collect()
    }

    // Scenario: the fingerprint v2's cost is what Argon2 takes: 1 to
    // 16,777,215 lanes, a pass at least, 8 KiB of memory per lane at least.
    // Until the measurement it is 64 MiB, three passes, one lane.
    #[test]
    fn a_fingerprint_cost_is_one_argon2_takes() {
        let unmeasured = FingerprintCost::UNMEASURED;
        assert_eq!(
            (
                unmeasured.memory_kib(),
                unmeasured.passes(),
                unmeasured.lanes()
            ),
            (64 * 1024, 3, 1)
        );
        assert_eq!(FingerprintCost::try_new(64 * 1024, 3, 1), Ok(unmeasured));
        assert!(FingerprintCost::try_new(8, 1, 1).is_ok());
        assert!(FingerprintCost::try_new(8 * 0xFF_FFFF, 1, 0xFF_FFFF).is_ok());
        assert_eq!(
            FingerprintCost::try_new(64, 1, 0),
            Err(FingerprintCostError::Lanes(0))
        );
        assert_eq!(
            FingerprintCost::try_new(u32::MAX, 1, 0x100_0000),
            Err(FingerprintCostError::Lanes(0x100_0000))
        );
        assert_eq!(
            FingerprintCost::try_new(64, 0, 1),
            Err(FingerprintCostError::NoPass)
        );
        assert_eq!(
            FingerprintCost::try_new(31, 1, 4),
            Err(FingerprintCostError::TooLittleMemory {
                memory_kib: 31,
                lanes: 4
            })
        );
    }

    // Scenario: a fingerprint is five words; another count is refused with
    // it.
    #[test]
    fn the_word_lists_take_their_count() {
        assert!(Fingerprint::try_new(words(5)).is_ok());
        assert_eq!(
            Fingerprint::try_new(words(4)),
            Err(WordCountError::Fingerprint { got: 4 })
        );
        assert!(Fingerprint::try_new(words(6)).is_err());
    }
}
