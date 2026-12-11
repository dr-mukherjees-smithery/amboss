use crate::KeyPassword;
use crate::fingerprint::fingerprint_digest_v2;
use crate::test_keys::{ALICE_PK, BOB_PK, DAVE_PK};
use crate::{CryptoEffects, CryptoEffectsError, FsHandshake, FsSendSessionState, PublicKey};
use crate::{DeletedKeys, EphemeralKeyPrefix};
use crate::{FingerprintCost, FingerprintDigest};
use amboss_device_info::AppId;
use amboss_random::SystemRng;
use amboss_secure_hardware::{check_tag, delete_ephemeral_of};
use p256::SecretKey;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

use super::capability::{fs_accept_transcript, fs_init_transcript, fs_session_kdf_info, kdf_info};

/// Format-honest crypto double: no real HKDF/AES, but the SAME derivations
/// and the same failure modes as production.
///
/// The old base64-passthrough version hid a real bug: production's KDF
/// context was role-asymmetric (it embedded the tag and local/peer order),
/// so cross-device decryption always failed on hardware — while every
/// integration test passed, because the mock never derived anything. This
/// mock closes that class: `encrypt` computes the canonical KDF info
/// exactly like production (`kdf_info` is the shared function) and
/// prefixes its SHA-256 to the payload; `decrypt` recomputes it from ITS
/// OWN key material and rejects on mismatch, mirroring the AES-GCM tag
/// failure. If the two sides would derive different keys in production,
/// the mock now fails the same way.
///
/// Identity: persona tags map to the fixed mocked persona keys, so a
/// TestApp's crypto identity equals its profile key (which is what peers
/// use as `peer_public_key`); every other tag gets a random-but-stable key
/// per instance.
pub struct MockCrypto {
    /// Names every derivation's label, as the real capability's does.
    app_id: AppId,
    keys: HashMap<String, PublicKey>,
    fs_outbound: HashMap<PublicKey, MockOutboundFsSession>,
    fs_inbound: HashMap<PublicKey, MockInboundFsSession>,
    /// What [`CryptoEffects::is_secure_hardware_available`] reports —
    /// `true` by default (the common tier); integration tests flip it to
    /// exercise the software-tier-only key rotation.
    hardware_available: bool,
    /// What [`CryptoEffects::confirm_user_presence`] answers.
    presence_granted: bool,
    /// Whether a confirmed presence counts (the real capability's window,
    /// without the clock).
    presence_window: bool,
    /// What [`CryptoEffects::is_device_secure`] reports — locked by
    /// default.
    device_secure: bool,
    /// Whether [`CryptoEffects::fingerprint_v2`] caps each part of the cost
    /// asked at [`Self::CHEAP_FINGERPRINT_COST`]'s – not by default.
    cheap_fingerprints: bool,
}

impl MockCrypto {
    pub fn new(app_id: AppId) -> Self {
        Self {
            app_id,
            keys: HashMap::new(),
            fs_outbound: HashMap::new(),
            fs_inbound: HashMap::new(),
            hardware_available: true,
            presence_granted: true,
            presence_window: false,
            device_secure: true,
            cheap_fingerprints: false,
        }
    }
}

/// Mock twin of the capability's `OutboundFsSession`: real random
/// ephemerals (so sessions are distinguishable) but a digest instead of a
/// derived AES key.
enum MockOutboundFsSession {
    Pending {
        ephemeral_public: PublicKey,
    },
    Established {
        digest: [u8; 32],
        peer_ephemeral: PublicKey,
    },
}

struct MockInboundFsSession {
    digest: [u8; 32],
    initiator_ephemeral: PublicKey,
    own_ephemeral: PublicKey,
}

impl MockCrypto {
    /// The cost a mock set to [`Self::set_cheap_fingerprints`] computes at
    /// most – memory in KiB, passes, lanes: no time in a debug build.
    const CHEAP_FINGERPRINT_COST: (u32, u32, u32) = (64, 1, 1);

    /// Computes every fingerprint v2 at no more than 64 KiB, one pass, one
    /// lane, whatever cost the app asks: for tests that compute the words of
    /// many keys in a debug build. The words are then not the app's; both
    /// sides of a test must be set alike.
    pub fn set_cheap_fingerprints(&mut self) {
        self.cheap_fingerprints = true;
    }

    /// Simulates the Android < 12 software-key tier — identity-key
    /// rotation only runs there.
    pub fn set_software_tier(&mut self) {
        self.hardware_available = false;
    }

    /// Simulates a phone without a screen lock.
    pub fn set_device_insecure(&mut self) {
        self.device_secure = false;
    }

    /// Makes every presence check answer "declined" — and closes an open
    /// presence window (the mock has no clock to let it expire).
    pub fn set_presence_declined(&mut self) {
        self.presence_granted = false;
        self.presence_window = false;
    }

    /// The digest both sides must agree on — stands in for the derived
    /// AES key. Symmetric iff [`kdf_info`] is.
    fn pair_digest(&mut self, tag: &str, peer: &PublicKey) -> Result<[u8; 32], CryptoEffectsError> {
        let local = self.get_or_create_public_key(tag.to_string(), None)?;
        Ok(Sha256::digest(kdf_info(self.app_id, &local, peer)).into())
    }
}

/// Stands in for the fs session's HKDF output: a digest of the SAME
/// binding production feeds its KDF ([`fs_session_kdf_info`] is the
/// shared function) — if the two sides would derive different session
/// keys in production, the mock digests differ the same way.
fn fs_session_digest(
    app_id: AppId,
    ephemeral_initiator: &PublicKey,
    ephemeral_acceptor: &PublicKey,
    static_initiator: &PublicKey,
    static_acceptor: &PublicKey,
) -> [u8; 32] {
    Sha256::digest(fs_session_kdf_info(
        app_id,
        ephemeral_initiator,
        ephemeral_acceptor,
        static_initiator,
        static_acceptor,
    ))
    .into()
}

/// What production's AES-GCM adds to a plaintext: a 12-byte nonce and a
/// 16-byte tag. The mock's digest prefix is cut to it, so a sealed frame
/// is exactly as long as in production — a message at a budget fits or
/// overflows here as it does on a device.
const MOCK_SEAL_OVERHEAD: usize = 12 + 16;

/// Digest-prefix "seal" shared by the pair and fs-session mock paths —
/// see [`MockCrypto::encrypt`].
fn mock_seal(digest: &[u8; 32], plaintext: &[u8]) -> String {
    use base64::Engine;
    let mut out = Vec::with_capacity(MOCK_SEAL_OVERHEAD + plaintext.len());
    out.extend_from_slice(&digest[..MOCK_SEAL_OVERHEAD]);
    out.extend_from_slice(plaintext);
    base64::engine::general_purpose::STANDARD.encode(out)
}

/// Digest-checking "open" — fails exactly where production's AEAD tag
/// check would. See [`MockCrypto::decrypt`].
fn mock_open(digest: &[u8; 32], b64: &str) -> Result<Vec<u8>, CryptoEffectsError> {
    use base64::Engine;
    let buf = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| {
            CryptoEffectsError::DecryptionFailedInvalidCiphertext(format!(
                "mock ciphertext is not base64: {e}"
            ))
        })?;
    if buf.len() < MOCK_SEAL_OVERHEAD {
        return Err(CryptoEffectsError::DecryptionFailedCiphertextTooShort(
            "mock ciphertext shorter than its digest".into(),
        ));
    }
    let (header, payload) = buf.split_at(MOCK_SEAL_OVERHEAD);
    if header != &digest[..MOCK_SEAL_OVERHEAD] {
        return Err(CryptoEffectsError::DecryptionFailed(
            "mock digest mismatch (the two sides derived different keys)".into(),
        ));
    }
    Ok(payload.to_vec())
}

/// The `"{name}_key"` persona tags resolve to the fixed mocked keys, so a
/// test that names a persona's key gets the same bytes the fixtures use.
fn persona_key(tag: &str) -> Option<[u8; 33]> {
    match tag {
        "alice_key" => Some(ALICE_PK),
        "bob_key" => Some(BOB_PK),
        "dave_key" => Some(DAVE_PK),
        _ => None,
    }
}

impl CryptoEffects for MockCrypto {
    fn get_or_create_public_key(
        &mut self,
        tag: String,
        _password: Option<KeyPassword>,
    ) -> Result<PublicKey, CryptoEffectsError> {
        check_tag(&tag)?;
        if let Some(key) = self.keys.get(&tag) {
            return Ok(*key);
        }
        let key = match persona_key(&tag) {
            Some(fixed) => PublicKey::try_new_from_slice(&fixed)?,
            None => PublicKey::try_new_from_slice(&mock_pubkey())?,
        };
        self.keys.insert(tag, key);
        Ok(key)
    }

    /// Symmetric like real ECDH: derived from the canonical (sorted) key
    /// pair, so both sides of a pair compute the same bytes — the property
    /// every consumer of a shared secret depends on.
    fn derive_shared_secret(
        &mut self,
        tag: String,
        peer_public_key: PublicKey,
    ) -> Result<Vec<u8>, CryptoEffectsError> {
        let local = self.get_or_create_public_key(tag, None)?;
        let (lo, hi) = if local.as_bytes() <= peer_public_key.as_bytes() {
            (local.as_bytes(), peer_public_key.as_bytes())
        } else {
            (peer_public_key.as_bytes(), local.as_bytes())
        };
        Ok(Sha256::digest([lo as &[u8], hi].concat()).to_vec())
    }

    /// Same SHAPE as production (base64 String out) and the same key
    /// agreement: the payload is prefixed with the pair digest, which the
    /// receiving side must reproduce to open the frame. No cipher — the
    /// mock proves key agreement and plumbing, not confidentiality.
    fn encrypt(
        &mut self,
        tag: String,
        _password: Option<KeyPassword>,
        peer_public_key: PublicKey,
        plaintext: Vec<u8>,
    ) -> Result<String, CryptoEffectsError> {
        let digest = self.pair_digest(&tag, &peer_public_key)?;
        Ok(mock_seal(&digest, &plaintext))
    }

    /// See [`Self::encrypt`]. Errors mirror production: invalid base64 →
    /// invalid ciphertext; short frame → too short; digest mismatch →
    /// `DecryptionFailed`, exactly where production's AES-GCM tag check
    /// would fail because the two sides derived different keys.
    fn decrypt(
        &mut self,
        tag: String,
        _password: Option<KeyPassword>,
        peer_public_key: PublicKey,
        ciphertext_nounce_b64: String,
    ) -> Result<Vec<u8>, CryptoEffectsError> {
        let expected = self.pair_digest(&tag, &peer_public_key)?;
        mock_open(&expected, &ciphertext_nounce_b64)
    }

    /// Format-honest like encrypt/decrypt: the mock signature binds the
    /// SIGNER'S KEY and a payload digest, and [`Self::verify`] actually
    /// checks both — so a forged claimant, a tampered payload, or a
    /// signature from the wrong device fails in tests exactly as a real
    /// ECDSA check would. No real curve math — authorship binding only.
    fn sign(&mut self, tag: String, payload: Vec<u8>) -> Result<Vec<u8>, CryptoEffectsError> {
        let signer = self.get_or_create_public_key(tag, None)?;
        Ok(mock_signature(signer.as_bytes(), &payload))
    }

    fn verify(
        &mut self,
        payload: Vec<u8>,
        signer_public_key: PublicKey,
        signature_der: Vec<u8>,
    ) -> Result<bool, CryptoEffectsError> {
        Ok(signature_der == mock_signature(signer_public_key.as_bytes(), &payload))
    }

    fn delete_key(
        &mut self,
        tag: String,
        _password: Option<KeyPassword>,
    ) -> Result<(), CryptoEffectsError> {
        check_tag(&tag)?;
        self.keys.remove(&tag);
        Ok(())
    }

    fn delete_ephemeral_keys(
        &mut self,
        prefix: EphemeralKeyPrefix,
        except: Vec<String>,
    ) -> Result<DeletedKeys, CryptoEffectsError> {
        let tags = self.keys.keys().cloned().collect();
        delete_ephemeral_of(prefix, &except, tags, |tag| {
            self.keys.remove(tag);
            Ok(())
        })
    }

    fn is_secure_hardware_available(&mut self) -> Result<bool, CryptoEffectsError> {
        Ok(self.hardware_available)
    }

    // Mock fs sessions mirror the capability exactly — same transcripts,
    // same idempotence, same failure points — with the mock sign/verify
    // pair standing in for ECDSA and a shared-info digest for the HKDF.

    fn begin_fs_session(
        &mut self,
        tag: String,
        peer_public_key: PublicKey,
    ) -> Result<FsHandshake, CryptoEffectsError> {
        let own_static = self.get_or_create_public_key(tag.clone(), None)?;
        let ephemeral_public = match self.fs_outbound.get(&peer_public_key) {
            Some(MockOutboundFsSession::Pending { ephemeral_public }) => *ephemeral_public,
            _ => {
                let public = PublicKey::try_new_from_slice(&mock_pubkey())?;
                self.fs_outbound.insert(
                    peer_public_key,
                    MockOutboundFsSession::Pending {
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
                let public = PublicKey::try_new_from_slice(&mock_pubkey())?;
                let digest = fs_session_digest(
                    self.app_id,
                    &init.ephemeral_public_key,
                    &public,
                    &peer_public_key,
                    &own_static,
                );
                self.fs_inbound.insert(
                    peer_public_key,
                    MockInboundFsSession {
                        digest,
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
            Some(MockOutboundFsSession::Established { peer_ephemeral, .. })
                if *peer_ephemeral == accept.ephemeral_public_key =>
            {
                return Ok(());
            }
            Some(MockOutboundFsSession::Pending { ephemeral_public }) => *ephemeral_public,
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
        let digest = fs_session_digest(
            self.app_id,
            &own_ephemeral,
            &accept.ephemeral_public_key,
            &own_static,
            &peer_public_key,
        );
        self.fs_outbound.insert(
            peer_public_key,
            MockOutboundFsSession::Established {
                digest,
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
            Some(MockOutboundFsSession::Pending { .. }) => FsSendSessionState::Pending,
            Some(MockOutboundFsSession::Established { .. }) => FsSendSessionState::Established,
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
        let Some(MockOutboundFsSession::Established { digest, .. }) =
            self.fs_outbound.get(&peer_public_key)
        else {
            return Err(CryptoEffectsError::EncryptionFailed(
                "no established fs sending session with this peer".into(),
            ));
        };
        // The mock's sealed text, as the bytes a frame carries.
        Ok(mock_seal(digest, &plaintext).into_bytes())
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
        let sealed = String::from_utf8(ciphertext_nonce).map_err(|err| {
            CryptoEffectsError::DecryptionFailedInvalidCiphertext(err.to_string())
        })?;
        mock_open(&session.digest, &sealed)
    }

    fn fingerprint_v2(
        &mut self,
        key: PublicKey,
        cost: FingerprintCost,
    ) -> Result<FingerprintDigest, CryptoEffectsError> {
        let computed = if self.cheap_fingerprints {
            let (memory_kib, passes, lanes) = Self::CHEAP_FINGERPRINT_COST;
            FingerprintCost::try_new(
                cost.memory_kib().min(memory_kib),
                cost.passes().min(passes),
                cost.lanes().min(lanes),
            )?
        } else {
            cost
        };
        Ok(fingerprint_digest_v2(self.app_id, &key, computed)?)
    }

    fn confirm_user_presence(&mut self, _reason: String) -> Result<bool, CryptoEffectsError> {
        self.presence_window = self.presence_granted;
        Ok(self.presence_granted)
    }

    fn user_presence_confirmed(&mut self) -> Result<bool, CryptoEffectsError> {
        Ok(self.presence_window)
    }

    fn is_device_secure(&mut self) -> Result<bool, CryptoEffectsError> {
        Ok(self.device_secure)
    }
}

/// The mock signature: a label, the signer's key and a payload digest,
/// truncated to the real DER maximum ([`MOCK_SIGNATURE_LEN`]) so every
/// wire budget the domain pins against 72-byte signatures holds under
/// the mock too.
fn mock_signature(signer: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut signature = b"mock-sig:".to_vec();
    signature.extend_from_slice(signer);
    signature.extend_from_slice(&Sha256::digest(payload));
    signature.truncate(MOCK_SIGNATURE_LEN);
    signature
}

/// The longest DER-encoded P-256 ECDSA signature.
const MOCK_SIGNATURE_LEN: usize = 72;

fn mock_pubkey() -> [u8; 33] {
    compressed(&SecretKey::random(&mut SystemRng))
}

fn compressed(secret: &SecretKey) -> [u8; 33] {
    secret
        .public_key()
        .to_encoded_point(true)
        .as_bytes()
        .try_into()
        .unwrap_or([0; 33])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TEST_APP;

    // Scenario: the on-air keys of the runs before go in the mock as on a
    // phone; the one of this run and the device's stay as they are.
    #[test]
    fn the_mocks_throwaway_keys_go_the_one_in_use_and_the_devices_stay() {
        let prefix = EphemeralKeyPrefix::try_new("app.ephemeral.").unwrap();
        let mut crypto = MockCrypto::new(TEST_APP);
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
        for (tag, key, stays) in tags
            .into_iter()
            .zip(before)
            .zip([true, false, true])
            .map(|((tag, key), stays)| (tag, key, stays))
        {
            let there = crypto.get_or_create_public_key(tag, None).unwrap();
            assert_eq!(there == key, stays);
        }
    }

    /// The property the old passthrough mock could not test: what one
    /// device's mock seals, the OTHER device's mock opens — and a third
    /// party cannot.
    #[test]
    fn mock_cross_device_round_trip_and_bystander_rejection() {
        let mut alice = MockCrypto::new(TEST_APP);
        let mut bob = MockCrypto::new(TEST_APP);
        let mut eve = MockCrypto::new(TEST_APP);
        let alice_pub = alice
            .get_or_create_public_key("alice_key".into(), None)
            .unwrap();
        let bob_pub = bob
            .get_or_create_public_key("bob_key".into(), None)
            .unwrap();
        eve.get_or_create_public_key("eve_key".into(), None)
            .unwrap();

        let sealed = alice
            .encrypt("alice_key".into(), None, bob_pub, b"hello".to_vec())
            .unwrap();
        let opened = bob
            .decrypt("bob_key".into(), None, alice_pub, sealed.clone())
            .expect("the peer must open the frame");
        assert_eq!(opened, b"hello");
        assert!(
            eve.decrypt("eve_key".into(), None, alice_pub, sealed)
                .is_err(),
            "a bystander's derivation must not match"
        );
    }

    /// The mock fs session mirrors production: handshake first, then the
    /// initiator's frames open on the acceptor's side — and neither an
    /// un-handshaken sender nor a bystander gets anywhere.
    #[test]
    fn mock_fs_session_round_trip_and_enforcement() {
        let mut alice = MockCrypto::new(TEST_APP);
        let mut bob = MockCrypto::new(TEST_APP);
        let mut eve = MockCrypto::new(TEST_APP);
        let alice_pub = alice
            .get_or_create_public_key("alice_key".into(), None)
            .unwrap();
        let bob_pub = bob
            .get_or_create_public_key("bob_key".into(), None)
            .unwrap();
        eve.get_or_create_public_key("eve_key".into(), None)
            .unwrap();

        assert!(
            alice
                .fs_session_encrypt(bob_pub, b"too early".to_vec())
                .is_err(),
            "sealing without a handshake must fail — the old passthrough would have hidden this"
        );

        let init = alice.begin_fs_session("alice_key".into(), bob_pub).unwrap();
        let accept = bob
            .accept_fs_session("bob_key".into(), alice_pub, init)
            .unwrap();
        alice
            .complete_fs_session("alice_key".into(), bob_pub, accept)
            .unwrap();

        let sealed = alice
            .fs_session_encrypt(bob_pub, b"hello".to_vec())
            .unwrap();
        assert_eq!(
            bob.fs_session_decrypt(alice_pub, sealed.clone()).unwrap(),
            b"hello"
        );
        assert!(
            eve.fs_session_decrypt(alice_pub, sealed).is_err(),
            "a bystander has no receiving session"
        );
    }

    // Scenario: a tag no phone takes – it reads as another key's second name
    // – is refused here, too.
    #[test]
    fn a_tag_no_phone_takes_is_refused() {
        let mut crypto = MockCrypto::new(TEST_APP);
        let tag = amboss_secure_hardware::stored_names::second_key("leaf_1");
        let refused = |answer: Result<(), CryptoEffectsError>| {
            matches!(answer, Err(CryptoEffectsError::TagWrongFormat { .. }))
        };
        assert!(refused(
            crypto.get_or_create_public_key(tag.clone(), None).map(drop)
        ));
        assert!(refused(crypto.sign(tag.clone(), vec![1]).map(drop)));
        assert!(refused(crypto.delete_key(tag, None)));
    }

    // Scenario: a tag no persona owns gets a key of its own, another at
    // every draw.
    #[test]
    fn an_unowned_tags_keys_are_drawn_anew() {
        assert_ne!(mock_pubkey(), mock_pubkey());
    }

    /// Persona identity: the crypto key for a persona tag equals the fixed
    /// mocked profile key — otherwise every sealed integration frame would
    /// be derived against a key no peer knows.
    #[test]
    fn persona_tags_map_to_the_fixed_mocked_keys() {
        let mut mock = MockCrypto::new(TEST_APP);
        let alice = mock
            .get_or_create_public_key("alice_key".into(), None)
            .unwrap();
        assert_eq!(alice.as_bytes(), &ALICE_PK);
    }

    // Scenario: a test computes the words of many keys in a debug build, where
    // Argon2id at the app's cost takes seconds a key. A mock set to cheap
    // fingerprints computes them at the cheap cost whatever the app asks – each
    // part of the cost asked capped at the cheap one's, so a cost below it is
    // taken as it is; a mock left as it is computes the cost asked.
    #[test]
    fn cheap_fingerprints_cap_the_cost_asked() {
        let key = PublicKey::try_new_from_slice(&ALICE_PK).unwrap();
        let cost = |memory_kib, passes, lanes| {
            FingerprintCost::try_new(memory_kib, passes, lanes).unwrap()
        };
        let digest = |cost| fingerprint_digest_v2(TEST_APP, &key, cost).unwrap();
        let cheapest = cost(64, 1, 1);
        let mut cheap = MockCrypto::new(TEST_APP);
        cheap.set_cheap_fingerprints();
        let mut asked = MockCrypto::new(TEST_APP);

        assert_eq!(
            cheap.fingerprint_v2(key, FingerprintCost::UNMEASURED),
            Ok(digest(cheapest))
        );
        assert_eq!(
            cheap.fingerprint_v2(key, cost(256, 2, 1)),
            Ok(digest(cheapest))
        );
        assert_eq!(
            cheap.fingerprint_v2(key, cost(16, 1, 2)),
            Ok(digest(cost(16, 1, 1)))
        );
        assert_eq!(
            cheap.fingerprint_v2(key, cost(8, 1, 1)),
            Ok(digest(cost(8, 1, 1)))
        );
        assert_eq!(
            asked.fingerprint_v2(key, cost(256, 2, 1)),
            Ok(digest(cost(256, 2, 1)))
        );
        assert_ne!(digest(cost(256, 2, 1)), digest(cheapest));
    }
}
