//! Cross-platform crypto façade over platform-secure hardware (iOS Secure Enclave / Android Keystore).
//!
//! Notes
//! -----
//! * Nonce is **random per message** (12 bytes) and is **not secret**; we prefix it to the ciphertext.
//! * Public keys are **compressed SEC1 P-256** (33 bytes: 0x02/0x03 + X).
//! * `tag` identifies the device’s private key in the secure hardware.

use crate::fingerprint::fingerprint_digest_v2;
use crate::label;
use crate::{CryptoEffects, FsHandshake, FsSendSessionState, KeyPassword};
pub use crate::{CryptoEffectsError, PublicKey};
use crate::{DeletedKeys, EphemeralKeyPrefix};
use crate::{FingerprintCost, FingerprintDigest};
use amboss_device_info::AppId;
use amboss_random::{RandomEffects as _, SystemRandom, SystemRng};
use amboss_secret_store::SecretStore;
use amboss_secure_hardware::{SecureHardware, SecureHardwareError};

use aes_gcm::{Aes256Gcm, Nonce, aead::Aead, aead::KeyInit};
use base64::{Engine as _, engine::general_purpose};
use hkdf::Hkdf;
use p256::ecdh::EphemeralSecret;
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier as _};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use sha2::Sha256;
use std::collections::HashMap;

/// The initiated (SENDING) half of a forward-secret session: the ephemeral
/// secret lives here — in memory only — between init and accept, then only
/// the derived key remains. Never persisted, by design: forward secrecy is
/// exactly the property that this material dies with the process.
enum OutboundFsSession {
    Pending {
        ephemeral_secret: EphemeralSecret,
        ephemeral_public: PublicKey,
    },
    Established {
        key: [u8; 32],
        peer_ephemeral: PublicKey,
    },
}

/// The accepted (RECEIVING) half: the initiator's ephemeral is kept so a
/// re-sent init converges on the same session instead of forking it.
struct InboundFsSession {
    key: [u8; 32],
    initiator_ephemeral: PublicKey,
    own_ephemeral: PublicKey,
}

pub struct CryptoCapability<S: SecureHardware, T: SecretStore> {
    /// Names every derivation's label (`<app id>:<purpose>:v1`).
    app_id: AppId,
    secure_hardware: S,
    secret_store: T,
    fs_outbound: HashMap<PublicKey, OutboundFsSession>,
    fs_inbound: HashMap<PublicKey, InboundFsSession>,
    /// Until when the owner's confirmed presence counts
    /// ([`CryptoEffects::confirm_user_presence`]).
    presence_until: Option<std::time::Instant>,
}

/// How long a confirmed presence counts
/// ([`CryptoEffects::user_presence_confirmed`]) — short enough that it never
/// outlives the owner's intent.
const PRESENCE_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

impl<S: SecureHardware, T: SecretStore> CryptoCapability<S, T> {
    pub fn new(app_id: AppId, secure_hardware: S, secret_store: T) -> Self {
        Self {
            app_id,
            secure_hardware,
            secret_store,
            fs_outbound: HashMap::new(),
            fs_inbound: HashMap::new(),
            presence_until: None,
        }
    }

    fn presence_window_open(&self) -> bool {
        self.presence_until
            .is_some_and(|until| std::time::Instant::now() < until)
    }

    /// HKDF context binding (produces a stable 32-byte symmetric key for a key PAIR).
    ///
    /// The context MUST be identical on both devices: the raw ECDH secret
    /// is symmetric, so everything bound into the KDF has to be symmetric
    /// too, or the two sides derive different AES keys and every decrypt
    /// fails its tag check. Hence no `tag` in the info (it embeds the
    /// local display name — different on each device) and the two public
    /// keys in canonical byte order instead of local/peer order. The tag
    /// still selects WHICH local private key signs into the ECDH — it
    /// just must not shape the derived key.
    fn kdf_key(
        &mut self,
        tag: &str,
        password: Option<KeyPassword>,
        peer_public_key: &PublicKey,
        shared: &[u8],
    ) -> Result<[u8; 32], CryptoEffectsError> {
        let local_pub = self.get_or_create_public_key(tag.to_string(), password)?;

        let info = kdf_info(self.app_id, &local_pub, peer_public_key);

        let hk = Hkdf::<Sha256>::new(None, shared);
        let mut key = [0u8; 32];
        hk.expand(&info, &mut key).map_err(|_| {
            CryptoEffectsError::KeyGeneration(
                "HKDF expand failed for symmetric key generation".into(),
            )
        })?;
        Ok(key)
    }
}

/// The canonical (role-symmetric) HKDF `info` for a key pair: version
/// label plus the two public keys in byte order. Shared with
/// [`MockCrypto`], which prefixes a digest of the SAME info to its
/// "ciphertext" so a mock decrypt fails exactly when a real one would —
/// the role-asymmetry bug hid precisely because the old mock skipped
/// this derivation.
///
/// [`MockCrypto`]: super::mock_crypto::MockCrypto
pub(crate) fn kdf_info(app_id: AppId, a: &PublicKey, b: &PublicKey) -> Vec<u8> {
    let (lo, hi) = if a.as_bytes() <= b.as_bytes() {
        (a.as_bytes(), b.as_bytes())
    } else {
        (b.as_bytes(), a.as_bytes())
    };
    [label(app_id, "ecdh-aes256gcm:v1:").as_slice(), lo, b":", hi].concat()
}

/// What the INITIATOR's static key signs over its fs-init: the fresh
/// ephemeral plus both static identities — binding the intended acceptor
/// so a captured init cannot be replayed at a third party. Shared with
/// [`MockCrypto`](crate::MockCrypto) (same reasoning as [`kdf_info`]).
pub(crate) fn fs_init_transcript(
    app_id: AppId,
    ephemeral_initiator: &PublicKey,
    static_initiator: &PublicKey,
    static_acceptor: &PublicKey,
) -> Vec<u8> {
    [
        label(app_id, "fs-init:v1:").as_slice(),
        ephemeral_initiator.as_bytes(),
        b":",
        static_initiator.as_bytes(),
        b":",
        static_acceptor.as_bytes(),
    ]
    .concat()
}

/// What the ACCEPTOR's static key signs over its fs-accept: both
/// ephemerals plus both statics — binding the accept to the exact init it
/// answers, so a stale or foreign accept cannot complete a handshake.
pub(crate) fn fs_accept_transcript(
    app_id: AppId,
    ephemeral_acceptor: &PublicKey,
    ephemeral_initiator: &PublicKey,
    static_acceptor: &PublicKey,
    static_initiator: &PublicKey,
) -> Vec<u8> {
    [
        label(app_id, "fs-accept:v1:").as_slice(),
        ephemeral_acceptor.as_bytes(),
        b":",
        ephemeral_initiator.as_bytes(),
        b":",
        static_acceptor.as_bytes(),
        b":",
        static_initiator.as_bytes(),
    ]
    .concat()
}

/// HKDF `info` for a forward-secret session key. Unlike [`kdf_info`] the
/// order is fixed (initiator first), not canonical-sorted: both sides know
/// their role from the handshake, and binding the roles rules out
/// reflection confusion. The statics ride along so the session key is
/// bound to WHO was authenticated, not just which ephemerals were used.
pub(crate) fn fs_session_kdf_info(
    app_id: AppId,
    ephemeral_initiator: &PublicKey,
    ephemeral_acceptor: &PublicKey,
    static_initiator: &PublicKey,
    static_acceptor: &PublicKey,
) -> Vec<u8> {
    [
        label(app_id, "fs-ecdhe-aes256gcm:v1:").as_slice(),
        ephemeral_initiator.as_bytes(),
        b":",
        ephemeral_acceptor.as_bytes(),
        b":",
        static_initiator.as_bytes(),
        b":",
        static_acceptor.as_bytes(),
    ]
    .concat()
}

/// Expands the raw ephemeral-ephemeral ECDH secret into the session's
/// AES-256 key, bound to the full handshake context.
fn fs_session_key(
    app_id: AppId,
    shared: &[u8],
    ephemeral_initiator: &PublicKey,
    ephemeral_acceptor: &PublicKey,
    static_initiator: &PublicKey,
    static_acceptor: &PublicKey,
) -> Result<[u8; 32], CryptoEffectsError> {
    let hk = Hkdf::<Sha256>::new(None, shared);
    let mut key = [0u8; 32];
    hk.expand(
        &fs_session_kdf_info(
            app_id,
            ephemeral_initiator,
            ephemeral_acceptor,
            static_initiator,
            static_acceptor,
        ),
        &mut key,
    )
    .map_err(|_| {
        CryptoEffectsError::KeyGeneration("HKDF expand failed for fs session key".into())
    })?;
    Ok(key)
}

/// Ephemeral-ephemeral ECDH: OUR secret half against the PEER's public
/// half. Pure software (`p256::ecdh`) on every tier — secure hardware
/// only ever signs the handshake.
pub(crate) fn fs_ecdh(
    own_secret: &EphemeralSecret,
    peer_ephemeral: &PublicKey,
) -> Result<Vec<u8>, CryptoEffectsError> {
    let peer_point = p256::PublicKey::from_sec1_bytes(peer_ephemeral.as_bytes()).map_err(|e| {
        CryptoEffectsError::KeyWrongFormat {
            reason: format!("fs ephemeral is not a valid P-256 point: {e}"),
        }
    })?;
    Ok(own_secret
        .diffie_hellman(&peer_point)
        .raw_secret_bytes()
        .to_vec())
}

pub(crate) fn fresh_ephemeral() -> Result<(EphemeralSecret, PublicKey), CryptoEffectsError> {
    let secret = EphemeralSecret::random(&mut SystemRng);
    let public = PublicKey::try_new_from_slice(
        p256::PublicKey::from(&secret)
            .to_encoded_point(true)
            .as_bytes(),
    )?;
    Ok((secret, public))
}

/// AES-256-GCM seal shared by the static-pair and fs-session paths:
/// base64 of `nonce(12b) || ciphertext`.
fn aes_seal(key: &[u8; 32], plaintext: &[u8]) -> Result<String, CryptoEffectsError> {
    aes_seal_raw(key, plaintext).map(|sealed| general_purpose::STANDARD.encode(sealed))
}

/// AES-256-GCM seal under `key`: `nonce(12b) || ciphertext`, raw bytes.
fn aes_seal_raw(key: &[u8; 32], plaintext: &[u8]) -> Result<Vec<u8>, CryptoEffectsError> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| CryptoEffectsError::EncryptionFailed(format!("AES key init failed: {e}")))?;

    let mut nonce_bytes = [0u8; 12];
    SystemRandom.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ct = cipher.encrypt(nonce, plaintext).map_err(|e| {
        CryptoEffectsError::EncryptionFailed(format!("AES-GCM encrypt failed: {e}"))
    })?;

    let mut out = Vec::with_capacity(12 + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);

    Ok(out)
}

/// AES-256-GCM open of [`aes_seal`]'s format.
fn aes_open(key: &[u8; 32], b64_nonce_ciphertext: &str) -> Result<Vec<u8>, CryptoEffectsError> {
    let buf = general_purpose::STANDARD
        .decode(b64_nonce_ciphertext.as_bytes())
        .map_err(|e| {
            CryptoEffectsError::DecryptionFailedInvalidCiphertext(format!(
                "Invalid ciphertext (base64): {e}"
            ))
        })?;
    aes_open_raw(key, &buf)
}

/// AES-256-GCM open of [`aes_seal_raw`]'s format.
fn aes_open_raw(key: &[u8; 32], buf: &[u8]) -> Result<Vec<u8>, CryptoEffectsError> {
    if buf.len() < 12 {
        return Err(CryptoEffectsError::DecryptionFailedCiphertextTooShort(
            "Ciphertext too short".into(),
        ));
    }

    let (nonce_bytes, ct) = buf.split_at(12);

    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| CryptoEffectsError::KeyGeneration(format!("AES key init failed: {e}")))?;
    let nonce = Nonce::from_slice(nonce_bytes);

    cipher
        .decrypt(nonce, ct)
        .map_err(|e| CryptoEffectsError::DecryptionFailed(format!("AES-GCM decrypt failed: {e}")))
}

impl<S: SecureHardware, T: SecretStore> CryptoEffects for CryptoCapability<S, T> {
    fn get_or_create_public_key(
        &mut self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, CryptoEffectsError> {
        let hw = &self.secure_hardware;
        match hw.get_public_key(tag.clone(), password) {
            Ok(pk) => Ok(pk),
            Err(SecureHardwareError::KeyRetrieval { .. }) => {
                hw.generate_key_pair(tag.clone(), password)?;
                Ok(hw.get_public_key(tag, password)?)
            }
            Err(e) => Err(e.into()),
        }
    }

    fn derive_shared_secret(
        &mut self,
        tag: String,
        peer_public_key: PublicKey,
    ) -> Result<Vec<u8>, CryptoEffectsError> {
        Ok(self
            .secure_hardware
            .get_shared_secret(tag, None, &peer_public_key)?)
    }

    /// Encrypt `plaintext` for `peer_public_key` using AES-256-GCM.
    /// Returns base64 of `nonce(12b) || ciphertext`.
    fn encrypt(
        &mut self,
        tag: String,
        password: Option<KeyPassword>,
        peer_public_key: PublicKey,
        plaintext: Vec<u8>,
    ) -> Result<String, CryptoEffectsError> {
        let shared_secret = self.derive_shared_secret(tag.clone(), peer_public_key)?;
        let key = self.kdf_key(&tag, password, &peer_public_key, &shared_secret)?;
        aes_seal(&key, &plaintext)
    }

    /// Decrypt base64(`nonce(12b)||ciphertext`) from `peer_public_key`.
    fn decrypt(
        &mut self,
        tag: String,
        password: Option<KeyPassword>,
        peer_public_key: PublicKey,
        b64_nonce_ciphertext: String,
    ) -> Result<Vec<u8>, CryptoEffectsError> {
        let shared = self.derive_shared_secret(tag.clone(), peer_public_key)?;
        let key = self.kdf_key(&tag, password, &peer_public_key, &shared)?;
        aes_open(&key, &b64_nonce_ciphertext)
    }

    fn sign(&mut self, tag: String, payload: Vec<u8>) -> Result<Vec<u8>, CryptoEffectsError> {
        Ok(self.secure_hardware.sign(tag, None, payload)?)
    }

    fn verify(
        &mut self,
        payload: Vec<u8>,
        signer_public_key: PublicKey,
        signature_der: Vec<u8>,
    ) -> Result<bool, CryptoEffectsError> {
        // signer_public_key is already compressed SEC1 (33 bytes)
        let vk = VerifyingKey::from_sec1_bytes(signer_public_key.as_bytes()).map_err(|_| {
            CryptoEffectsError::VerificationError("Invalid SEC1 public key bytes".into())
        })?;

        let sig = Signature::from_der(&signature_der)
            .map_err(|e| CryptoEffectsError::InvalidSignature(e.to_string()))?;

        Ok(vk.verify(&payload, &sig).is_ok())
    }

    fn delete_key(
        &mut self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<(), CryptoEffectsError> {
        Ok(self.secure_hardware.delete_key(tag, password)?)
    }

    fn delete_ephemeral_keys(
        &mut self,
        prefix: EphemeralKeyPrefix,
        except: Vec<String>,
    ) -> Result<DeletedKeys, CryptoEffectsError> {
        Ok(self.secure_hardware.delete_ephemeral_keys(prefix, except)?)
    }

    fn is_secure_hardware_available(&mut self) -> Result<bool, CryptoEffectsError> {
        Ok(self.secure_hardware.is_secure_hardware_available()?)
    }

    fn begin_fs_session(
        &mut self,
        tag: String,
        peer_public_key: PublicKey,
    ) -> Result<FsHandshake, CryptoEffectsError> {
        let own_static = self.get_or_create_public_key(tag.clone(), None)?;
        let ephemeral_public = match self.fs_outbound.get(&peer_public_key) {
            Some(OutboundFsSession::Pending {
                ephemeral_public, ..
            }) => *ephemeral_public,
            _ => {
                let (secret, public) = fresh_ephemeral()?;
                self.fs_outbound.insert(
                    peer_public_key,
                    OutboundFsSession::Pending {
                        ephemeral_secret: secret,
                        ephemeral_public: public,
                    },
                );
                public
            }
        };
        let signature_der = self.sign(
            tag,
            fs_init_transcript(
                self.app_id,
                &ephemeral_public,
                &own_static,
                &peer_public_key,
            ),
        )?;
        Ok(FsHandshake {
            ephemeral_public_key: ephemeral_public,
            signature_der,
        })
    }

    fn accept_fs_session(
        &mut self,
        tag: String,
        peer_public_key: PublicKey,
        init: FsHandshake,
    ) -> Result<FsHandshake, CryptoEffectsError> {
        let own_static = self.get_or_create_public_key(tag.clone(), None)?;
        if !self.verify(
            fs_init_transcript(
                self.app_id,
                &init.ephemeral_public_key,
                &peer_public_key,
                &own_static,
            ),
            peer_public_key,
            init.signature_der,
        )? {
            return Err(CryptoEffectsError::VerificationError(
                "fs-init signature does not verify against the initiator's static key".into(),
            ));
        }
        let own_ephemeral = match self.fs_inbound.get(&peer_public_key) {
            Some(existing) if existing.initiator_ephemeral == init.ephemeral_public_key => {
                existing.own_ephemeral
            }
            _ => {
                let (secret, public) = fresh_ephemeral()?;
                let shared = fs_ecdh(&secret, &init.ephemeral_public_key)?;
                let key = fs_session_key(
                    self.app_id,
                    &shared,
                    &init.ephemeral_public_key,
                    &public,
                    &peer_public_key,
                    &own_static,
                )?;
                self.fs_inbound.insert(
                    peer_public_key,
                    InboundFsSession {
                        key,
                        initiator_ephemeral: init.ephemeral_public_key,
                        own_ephemeral: public,
                    },
                );
                public
            }
        };
        let signature_der = self.sign(
            tag,
            fs_accept_transcript(
                self.app_id,
                &own_ephemeral,
                &init.ephemeral_public_key,
                &own_static,
                &peer_public_key,
            ),
        )?;
        Ok(FsHandshake {
            ephemeral_public_key: own_ephemeral,
            signature_der,
        })
    }

    fn complete_fs_session(
        &mut self,
        tag: String,
        peer_public_key: PublicKey,
        accept: FsHandshake,
    ) -> Result<(), CryptoEffectsError> {
        let own_static = self.get_or_create_public_key(tag, None)?;
        let own_ephemeral = match self.fs_outbound.get(&peer_public_key) {
            Some(OutboundFsSession::Established { peer_ephemeral, .. })
                if *peer_ephemeral == accept.ephemeral_public_key =>
            {
                // A re-delivered accept for the session already in use.
                return Ok(());
            }
            Some(OutboundFsSession::Pending {
                ephemeral_public, ..
            }) => *ephemeral_public,
            _ => {
                return Err(CryptoEffectsError::SharedSecretGeneration(
                    "no pending fs handshake with this peer".into(),
                ));
            }
        };
        if !self.verify(
            fs_accept_transcript(
                self.app_id,
                &accept.ephemeral_public_key,
                &own_ephemeral,
                &peer_public_key,
                &own_static,
            ),
            peer_public_key,
            accept.signature_der,
        )? {
            return Err(CryptoEffectsError::VerificationError(
                "fs-accept signature does not verify against the acceptor's static key \
                 and the pending ephemeral"
                    .into(),
            ));
        }
        let Some(OutboundFsSession::Pending {
            ephemeral_secret,
            ephemeral_public,
        }) = self.fs_outbound.remove(&peer_public_key)
        else {
            return Err(CryptoEffectsError::SharedSecretGeneration(
                "no pending fs handshake with this peer".into(),
            ));
        };
        let shared = fs_ecdh(&ephemeral_secret, &accept.ephemeral_public_key)?;
        let key = fs_session_key(
            self.app_id,
            &shared,
            &ephemeral_public,
            &accept.ephemeral_public_key,
            &own_static,
            &peer_public_key,
        )?;
        self.fs_outbound.insert(
            peer_public_key,
            OutboundFsSession::Established {
                key,
                peer_ephemeral: accept.ephemeral_public_key,
            },
        );
        Ok(())
    }

    fn fs_send_session_state(
        &mut self,
        peer_public_key: PublicKey,
    ) -> Result<FsSendSessionState, CryptoEffectsError> {
        Ok(match self.fs_outbound.get(&peer_public_key) {
            None => FsSendSessionState::None,
            Some(OutboundFsSession::Pending { .. }) => FsSendSessionState::Pending,
            Some(OutboundFsSession::Established { .. }) => FsSendSessionState::Established,
        })
    }

    fn end_fs_send_session(
        &mut self,
        peer_public_key: PublicKey,
    ) -> Result<(), CryptoEffectsError> {
        self.fs_outbound.remove(&peer_public_key);
        Ok(())
    }

    fn fs_session_encrypt(
        &mut self,
        peer_public_key: PublicKey,
        plaintext: Vec<u8>,
    ) -> Result<Vec<u8>, CryptoEffectsError> {
        let Some(OutboundFsSession::Established { key, .. }) =
            self.fs_outbound.get(&peer_public_key)
        else {
            return Err(CryptoEffectsError::EncryptionFailed(
                "no established fs sending session with this peer".into(),
            ));
        };
        aes_seal_raw(key, &plaintext)
    }

    fn fs_session_decrypt(
        &mut self,
        sender_public_key: PublicKey,
        ciphertext_nonce: Vec<u8>,
    ) -> Result<Vec<u8>, CryptoEffectsError> {
        let Some(session) = self.fs_inbound.get(&sender_public_key) else {
            return Err(CryptoEffectsError::DecryptionFailed(
                "no fs receiving session for this sender".into(),
            ));
        };
        aes_open_raw(&session.key, &ciphertext_nonce)
    }

    fn fingerprint_v2(
        &mut self,
        key: PublicKey,
        cost: FingerprintCost,
    ) -> Result<FingerprintDigest, CryptoEffectsError> {
        Ok(fingerprint_digest_v2(self.app_id, &key, cost)?)
    }

    fn confirm_user_presence(&mut self, reason: String) -> Result<bool, CryptoEffectsError> {
        let confirmed = self.secret_store.require_user_presence(reason)?;
        if confirmed {
            self.presence_until = Some(std::time::Instant::now() + PRESENCE_WINDOW);
        }
        Ok(confirmed)
    }

    fn user_presence_confirmed(&mut self) -> Result<bool, CryptoEffectsError> {
        Ok(self.presence_window_open())
    }

    fn is_device_secure(&mut self) -> Result<bool, CryptoEffectsError> {
        Ok(self.secret_store.is_device_secure()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TEST_APP;
    use amboss_secret_store::InMemorySecretStore;
    use amboss_secure_hardware::SoftwareSecureHardware;

    /// Real P-256 keys and real ECDH, in software — the platform keystores
    /// swapped for Amboss's in-memory doubles, everything else genuine. This
    /// is what lets these tests exercise the ACTUAL kdf/AES path across two
    /// simulated devices, which the base64-passthrough `MockCrypto` never
    /// touches (and which is exactly how the role-asymmetric-KDF bug hid).
    type TestCrypto = CryptoCapability<SoftwareSecureHardware, InMemorySecretStore>;

    // Scenario: the crypto tells whether the phone has a screen lock, as
    // its secret store reports it.
    #[test]
    fn the_crypto_reports_the_screen_lock() {
        let mut crypto = test_crypto();
        assert_eq!(crypto.is_device_secure(), Ok(true));
        crypto.secret_store.answer_device_secure(false);
        assert_eq!(crypto.is_device_secure(), Ok(false));
    }

    // Scenario: the crypto's fingerprint v2 of a key is the pure one's, at
    // the cost named – the mock's too, so two test phones agree with real
    // ones.
    #[test]
    fn the_crypto_tells_the_fingerprint_v2() {
        let cheap = FingerprintCost::try_new(8, 1, 1).expect("a cost");
        let key = PublicKey {
            bytes: crate::test_keys::BOB_PK,
        };
        let pure = fingerprint_digest_v2(TEST_APP, &key, cheap).expect("v2");
        assert_eq!(test_crypto().fingerprint_v2(key, cheap), Ok(pure));
        let mut mock = crate::MockCrypto::new(TEST_APP);
        assert_eq!(mock.fingerprint_v2(key, cheap), Ok(pure));
    }

    // Scenario: the phone is not unlocked since it started. Asked for a key,
    // the crypto tells it locked and makes none – it cannot tell whether one
    // is there –; unlocked, it makes the key.
    #[test]
    fn a_locked_phone_makes_no_key() {
        let mut crypto = test_crypto();
        crypto.secure_hardware.set_locked(true);
        let asked = crypto.get_or_create_public_key("device".to_string(), None);
        assert!(matches!(asked, Err(CryptoEffectsError::Locked { .. })));
        crypto.secure_hardware.set_locked(false);
        let none = crypto
            .secure_hardware
            .get_public_key("device".to_string(), None);
        assert!(matches!(
            none,
            Err(SecureHardwareError::KeyRetrieval { .. })
        ));
        assert!(
            crypto
                .get_or_create_public_key("device".to_string(), None)
                .is_ok()
        );
    }

    fn test_crypto() -> TestCrypto {
        CryptoCapability::new(
            TEST_APP,
            SoftwareSecureHardware::default(),
            InMemorySecretStore::default(),
        )
    }

    // Scenario: the presence is asked outside the command that needs it
    // (the prompt waits on a human; the command holds the model locks).
    // Confirmed, a short window opens, and the crypto tells it open.
    // Declined, no window opens.
    #[test]
    fn a_confirmed_presence_opens_a_window() {
        let mut crypto = test_crypto();
        assert!(!crypto.user_presence_confirmed().unwrap());
        assert!(crypto.confirm_user_presence("renew".into()).unwrap());
        assert!(crypto.user_presence_confirmed().unwrap());

        let mut declined = test_crypto();
        declined.secret_store.answer_presence(false);
        assert!(!declined.confirm_user_presence("renew".into()).unwrap());
        assert!(!declined.user_presence_confirmed().unwrap());
    }

    // Scenario: the app's throwaway keys of earlier runs go by their name.
    // The one in use signs on, and the device's too.
    #[test]
    fn the_throwaway_keys_go_and_nothing_else() {
        let prefix = EphemeralKeyPrefix::try_new("app.ephemeral.").unwrap();
        let mut crypto = test_crypto();
        let tags = ["leaf_1", "app.ephemeral.1", "app.ephemeral.2"].map(str::to_string);
        let before = tags
            .clone()
            .map(|tag| crypto.get_or_create_public_key(tag, None).unwrap());
        let in_use = vec![tags[2].clone()];
        assert_eq!(
            crypto.delete_ephemeral_keys(prefix, in_use.clone()),
            Ok(DeletedKeys {
                deleted: 1,
                left: 0
            })
        );
        assert_eq!(
            crypto.delete_ephemeral_keys(prefix, in_use),
            Ok(DeletedKeys::default())
        );
        let [device, earlier, in_use] =
            tags.map(|tag| crypto.get_or_create_public_key(tag, None).unwrap());
        assert_eq!([device, in_use], [before[0], before[2]]);
        assert_ne!(earlier, before[1]);
    }

    // Scenario: one key, one plaintext, sealed often – no nonce repeats
    // (AES-GCM breaks at the first that does), none is left zero.
    #[test]
    fn every_message_is_sealed_under_a_fresh_nonce() {
        let nonces: std::collections::HashSet<Vec<u8>> = (0..1000)
            .map(|_| aes_seal_raw(&[7; 32], b"payload").unwrap()[..12].to_vec())
            .collect();
        assert_eq!(nonces.len(), 1000);
        assert!(!nonces.contains([0; 12].as_slice()));
    }

    /// Two devices with DIFFERENT tags (production tags embed the user's
    /// display name via `own_key_tag`) and different key pairs. What Alice
    /// seals for Bob, Bob must open — the entire sealed-frame layer stands
    /// on this property, and only role-symmetric key derivation provides
    /// it: the raw ECDH secret is symmetric, so the KDF context must be
    /// too.
    #[test]
    fn cross_device_encrypt_decrypt_round_trips() {
        let mut alice = test_crypto();
        let mut bob = test_crypto();
        let alice_pub = alice
            .get_or_create_public_key("alice_key".to_string(), None)
            .unwrap();
        let bob_pub = bob
            .get_or_create_public_key("bob_key".to_string(), None)
            .unwrap();

        let plaintext = b"manifest page 1 of 1".to_vec();
        let sealed = alice
            .encrypt("alice_key".to_string(), None, bob_pub, plaintext.clone())
            .unwrap();

        let opened = bob
            .decrypt("bob_key".to_string(), None, alice_pub, sealed)
            .expect("Bob must be able to open what Alice sealed for him");
        assert_eq!(opened, plaintext);

        // And the reverse direction, over the same pair key.
        let reply = b"want-full: 3 items".to_vec();
        let sealed_back = bob
            .encrypt("bob_key".to_string(), None, alice_pub, reply.clone())
            .unwrap();
        let opened_back = alice
            .decrypt("alice_key".to_string(), None, bob_pub, sealed_back)
            .expect("Alice must be able to open Bob's reply");
        assert_eq!(opened_back, reply);
    }

    /// A third party without either private key must not be able to open
    /// the frame — the tag check has to reject a key derived from the
    /// wrong pair.
    #[test]
    fn third_party_cannot_open_the_frame() {
        let mut alice = test_crypto();
        let mut bob = test_crypto();
        let mut eve = test_crypto();
        let alice_pub = alice
            .get_or_create_public_key("alice_key".to_string(), None)
            .unwrap();
        let bob_pub = bob
            .get_or_create_public_key("bob_key".to_string(), None)
            .unwrap();
        eve.get_or_create_public_key("eve_key".to_string(), None)
            .unwrap();

        let sealed = alice
            .encrypt("alice_key".to_string(), None, bob_pub, b"secret".to_vec())
            .unwrap();
        assert!(
            eve.decrypt("eve_key".to_string(), None, alice_pub, sealed)
                .is_err(),
            "a bystander must not decrypt a frame sealed for someone else"
        );
    }

    /// Runs the full three-message handshake initiator → acceptor and
    /// returns nothing — sessions live inside the two cryptos.
    fn handshake(
        initiator: &mut TestCrypto,
        initiator_tag: &str,
        acceptor: &mut TestCrypto,
        acceptor_tag: &str,
    ) {
        let initiator_pub = initiator
            .get_or_create_public_key(initiator_tag.to_string(), None)
            .unwrap();
        let acceptor_pub = acceptor
            .get_or_create_public_key(acceptor_tag.to_string(), None)
            .unwrap();
        let init = initiator
            .begin_fs_session(initiator_tag.to_string(), acceptor_pub)
            .unwrap();
        let accept = acceptor
            .accept_fs_session(acceptor_tag.to_string(), initiator_pub, init)
            .unwrap();
        initiator
            .complete_fs_session(initiator_tag.to_string(), acceptor_pub, accept)
            .unwrap();
    }

    /// The forward-secrecy session in one round trip: what the initiator
    /// seals under the handshaken session, the acceptor opens — per
    /// DIRECTION (the reverse direction is its own handshake).
    #[test]
    fn fs_session_round_trips_per_direction() {
        let mut alice = test_crypto();
        let mut bob = test_crypto();
        handshake(&mut alice, "alice_key", &mut bob, "bob_key");

        let alice_pub = alice
            .get_or_create_public_key("alice_key".to_string(), None)
            .unwrap();
        let bob_pub = bob
            .get_or_create_public_key("bob_key".to_string(), None)
            .unwrap();
        assert_eq!(
            alice.fs_send_session_state(bob_pub).unwrap(),
            FsSendSessionState::Established
        );

        let sealed = alice
            .fs_session_encrypt(bob_pub, b"manifest page".to_vec())
            .unwrap();
        let opened = bob.fs_session_decrypt(alice_pub, sealed).unwrap();
        assert_eq!(opened, b"manifest page");

        // The reverse direction needs Bob's OWN handshake…
        assert!(
            bob.fs_session_encrypt(alice_pub, b"reply".to_vec())
                .is_err(),
            "no sending session without initiating one"
        );
        handshake(&mut bob, "bob_key", &mut alice, "alice_key");
        let sealed_back = bob
            .fs_session_encrypt(alice_pub, b"reply".to_vec())
            .unwrap();
        assert_eq!(
            alice.fs_session_decrypt(bob_pub, sealed_back).unwrap(),
            b"reply"
        );
    }

    /// THE property this whole layer exists for: an attacker who later
    /// steals BOTH static identity private keys — the full static-static
    /// ECDH capability — still cannot open a recorded fs-session frame.
    /// (Under the old static-pair scheme this exact derivation opened
    /// every recorded frame.)
    #[test]
    fn stolen_static_keys_cannot_open_recorded_fs_traffic() {
        let mut alice = test_crypto();
        let mut bob = test_crypto();
        handshake(&mut alice, "alice_key", &mut bob, "bob_key");
        let alice_pub = alice
            .get_or_create_public_key("alice_key".to_string(), None)
            .unwrap();
        let bob_pub = bob
            .get_or_create_public_key("bob_key".to_string(), None)
            .unwrap();

        // Recorded off the wire.
        let recorded = alice
            .fs_session_encrypt(bob_pub, b"the file bytes".to_vec())
            .unwrap();

        // Eve later extracts Alice's static private key and re-runs the
        // static-static derivation (what `encrypt`/`decrypt` key off).
        let shared = alice
            .derive_shared_secret("alice_key".to_string(), bob_pub)
            .unwrap();
        let hk = Hkdf::<Sha256>::new(None, &shared);
        let mut pair_key = [0u8; 32];
        hk.expand(&kdf_info(TEST_APP, &alice_pub, &bob_pub), &mut pair_key)
            .unwrap();
        assert!(
            aes_open_raw(&pair_key, &recorded).is_err(),
            "the static pair key must not open a forward-secret frame"
        );
    }

    /// A fresh handshake replaces the acceptor's receiving session — a
    /// frame recorded under the OLD session is sealed for good once the
    /// session is gone (session keys are never persisted or reused).
    #[test]
    fn frames_of_a_replaced_session_stay_sealed() {
        let mut alice = test_crypto();
        let mut bob = test_crypto();
        handshake(&mut alice, "alice_key", &mut bob, "bob_key");
        let alice_pub = alice
            .get_or_create_public_key("alice_key".to_string(), None)
            .unwrap();
        let bob_pub = bob
            .get_or_create_public_key("bob_key".to_string(), None)
            .unwrap();
        let old_frame = alice
            .fs_session_encrypt(bob_pub, b"old traffic".to_vec())
            .unwrap();

        alice.end_fs_send_session(bob_pub).unwrap();
        handshake(&mut alice, "alice_key", &mut bob, "bob_key");

        assert!(
            bob.fs_session_decrypt(alice_pub, old_frame).is_err(),
            "a frame from the replaced session must not open under the new key"
        );
    }

    /// The acceptor only answers an init actually signed by the claimed
    /// initiator — and only one addressed to THIS acceptor (the transcript
    /// binds the intended static key, so a captured init cannot be
    /// replayed at a third party).
    #[test]
    fn handshake_rejects_forged_or_misdirected_inits() {
        let mut alice = test_crypto();
        let mut bob = test_crypto();
        let mut carol = test_crypto();
        let alice_pub = alice
            .get_or_create_public_key("alice_key".to_string(), None)
            .unwrap();
        let bob_pub = bob
            .get_or_create_public_key("bob_key".to_string(), None)
            .unwrap();
        carol
            .get_or_create_public_key("carol_key".to_string(), None)
            .unwrap();

        let mut tampered = alice
            .begin_fs_session("alice_key".to_string(), bob_pub)
            .unwrap();
        *tampered.signature_der.last_mut().unwrap() ^= 0x01;
        assert!(matches!(
            bob.accept_fs_session("bob_key".to_string(), alice_pub, tampered),
            Err(CryptoEffectsError::VerificationError(_))
        ));

        // A genuine init for Bob, replayed at Carol.
        let for_bob = alice
            .begin_fs_session("alice_key".to_string(), bob_pub)
            .unwrap();
        assert!(matches!(
            carol.accept_fs_session("carol_key".to_string(), alice_pub, for_bob),
            Err(CryptoEffectsError::VerificationError(_))
        ));
    }

    /// An accept for an ABANDONED handshake (the initiator re-keyed in
    /// between) must not complete — and re-sent inits converge on ONE
    /// session instead of forking it.
    #[test]
    fn handshake_retries_converge_and_stale_accepts_fail() {
        let mut alice = test_crypto();
        let mut bob = test_crypto();
        let alice_pub = alice
            .get_or_create_public_key("alice_key".to_string(), None)
            .unwrap();
        let bob_pub = bob
            .get_or_create_public_key("bob_key".to_string(), None)
            .unwrap();

        let init_one = alice
            .begin_fs_session("alice_key".to_string(), bob_pub)
            .unwrap();
        let init_retry = alice
            .begin_fs_session("alice_key".to_string(), bob_pub)
            .unwrap();
        assert_eq!(
            init_one.ephemeral_public_key, init_retry.ephemeral_public_key,
            "a pending handshake retries with the SAME ephemeral"
        );
        let accept_one = bob
            .accept_fs_session("bob_key".to_string(), alice_pub, init_one)
            .unwrap();
        let accept_retry = bob
            .accept_fs_session("bob_key".to_string(), alice_pub, init_retry)
            .unwrap();
        assert_eq!(
            accept_one.ephemeral_public_key, accept_retry.ephemeral_public_key,
            "a re-sent init converges on the same session"
        );

        // Alice abandons and re-keys; the old accept is now stale.
        let stale = accept_one;
        alice.end_fs_send_session(bob_pub).unwrap();
        alice
            .begin_fs_session("alice_key".to_string(), bob_pub)
            .unwrap();
        assert!(matches!(
            alice.complete_fs_session("alice_key".to_string(), bob_pub, stale),
            Err(CryptoEffectsError::VerificationError(_))
        ));
    }
}
