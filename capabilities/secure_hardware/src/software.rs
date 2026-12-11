//! Real P-256 keys and real ECDH in software, kept in memory: what a test,
//! a CLI or a host without a key store uses where the chip would be. The
//! keys are gone when the value is. They are drawn from the system's
//! generator, or from one a test hands in ([`SoftwareSecureHardware::drawing_from`]).

use crate::ephemeral_keys::delete_ephemeral_of;
use crate::{DeletedKeys, EphemeralKeyPrefix};
use crate::{KeyPassword, PublicKey, SecureHardware, SecureHardwareError, check_tag};
use amboss_random::{RandomEffects, SystemRng};
use p256::SecretKey;
use p256::ecdsa::{Signature, SigningKey, signature::Signer as _};
use p256::elliptic_curve::rand_core::{self, CryptoRng, RngCore, impls};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

#[derive(Default)]
pub struct SoftwareSecureHardware {
    keys: Mutex<HashMap<String, SoftwareKey>>,
    /// Whether the phone it stands for is not unlocked since it started.
    locked: AtomicBool,
    /// Whether keys made now are two, as Android below 12 makes them
    /// ([`Self::set_separate_agreement`]).
    separate_agreement: AtomicBool,
    /// Where its keys are drawn from.
    source: KeySource,
}

/// Where a store's keys are drawn from.
#[derive(Default)]
enum KeySource {
    /// The system's generator ([`SystemRng`]).
    #[default]
    System,
    /// The generator the store was made with
    /// ([`SoftwareSecureHardware::drawing_from`]): a test's.
    Given(Box<dyn RandomEffects + Send + Sync>),
}

impl KeySource {
    fn draw_key(&self) -> SecretKey {
        match self {
            Self::System => SecretKey::random(&mut SystemRng),
            Self::Given(random) => SecretKey::random(&mut Drawing(random.as_ref())),
        }
    }
}

/// A given generator as the `rand_core` 0.6 generator `p256` draws a key
/// with: every draw is the generator's.
struct Drawing<'a>(&'a (dyn RandomEffects + Send + Sync));

impl RngCore for Drawing<'_> {
    fn next_u32(&mut self) -> u32 {
        impls::next_u32_via_fill(self)
    }

    fn next_u64(&mut self) -> u64 {
        self.0.next_u64()
    }

    fn fill_bytes(&mut self, bytes: &mut [u8]) {
        self.0.fill_bytes(bytes);
    }

    fn try_fill_bytes(&mut self, bytes: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(bytes);
        Ok(())
    }
}

/// Only a store made with a generator of its own draws through it
/// ([`SoftwareSecureHardware::drawing_from`]), and only a test makes one so:
/// the generator's strength is the caller's word.
impl CryptoRng for Drawing<'_> {}

/// The key under a tag: the one that signs, and the one that agrees where it
/// is another.
struct SoftwareKey {
    signing: SecretKey,
    agreement: Option<SecretKey>,
}

impl SoftwareKey {
    fn agreement(&self) -> &SecretKey {
        self.agreement.as_ref().unwrap_or(&self.signing)
    }
}

impl SoftwareSecureHardware {
    /// A store whose keys are drawn from `random`: on a seeded generator
    /// (`MockRandom::seeded`) the same keys at every run, so a test of
    /// what depends on two keys' order runs one order every time. Never
    /// for a release: a key drawn from a known stream is a known key.
    /// [`Self::default`] draws from the system's generator.
    pub fn drawing_from(random: impl RandomEffects + Send + Sync + 'static) -> Self {
        Self {
            source: KeySource::Given(Box::new(random)),
            ..Self::default()
        }
    }

    /// Keys made from now on are made as Android below 12 makes them, or
    /// not: one that signs and another that agrees
    /// ([`SecureHardware::get_agreement_public_key`]). The keys made before
    /// stay as they are.
    pub fn set_separate_agreement(&self, separate: bool) {
        self.separate_agreement.store(separate, SeqCst);
    }

    /// Locks it or unlocks it. Locked, it is a phone not unlocked since it
    /// started: every key call answers [`SecureHardwareError::Locked`] and
    /// changes nothing.
    pub fn set_locked(&self, locked: bool) {
        self.locked.store(locked, SeqCst);
    }

    fn unlocked(&self, tag: &str) -> Result<(), SecureHardwareError> {
        match self.locked.load(SeqCst) {
            true => Err(SecureHardwareError::Locked {
                tag: tag.to_string(),
                reason: "the phone is not unlocked since it started".to_string(),
            }),
            false => Ok(()),
        }
    }

    fn with_key<T>(
        &self,
        tag: &str,
        use_key: impl FnOnce(&SoftwareKey) -> Result<T, SecureHardwareError>,
    ) -> Result<T, SecureHardwareError> {
        check_tag(tag)?;
        self.unlocked(tag)?;
        let keys = self.keys.lock().map_err(|_| poisoned())?;
        let key = keys
            .get(tag)
            .ok_or_else(|| SecureHardwareError::KeyRetrieval {
                tag: tag.to_string(),
                reason: "no key under this tag".to_string(),
            })?;
        use_key(key)
    }
}

fn poisoned() -> SecureHardwareError {
    SecureHardwareError::ApiCall("the software key store's lock was poisoned".to_string())
}

fn no_password(password: Option<KeyPassword>) {
    if let Some(password) = password {
        match password {}
    }
}

fn public_key_of(key: &SecretKey) -> Result<PublicKey, SecureHardwareError> {
    PublicKey::try_new_from_slice(key.public_key().to_encoded_point(true).as_bytes())
        .map_err(SecureHardwareError::from)
}

impl SecureHardware for SoftwareSecureHardware {
    fn get_public_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, SecureHardwareError> {
        no_password(password);
        self.with_key(&tag, |key| public_key_of(&key.signing))
    }

    fn get_agreement_public_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, SecureHardwareError> {
        no_password(password);
        self.with_key(&tag, |key| public_key_of(key.agreement()))
    }

    fn sign(
        &self,
        tag: String,
        password: Option<KeyPassword>,
        data: Vec<u8>,
    ) -> Result<Vec<u8>, SecureHardwareError> {
        no_password(password);
        self.with_key(&tag, |key| {
            let signature: Signature = SigningKey::from(&key.signing).sign(&data);
            Ok(signature.to_der().as_bytes().to_vec())
        })
    }

    fn generate_key_pair(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<(), SecureHardwareError> {
        no_password(password);
        check_tag(&tag)?;
        self.unlocked(&tag)?;
        let key = SoftwareKey {
            signing: self.source.draw_key(),
            agreement: self
                .separate_agreement
                .load(SeqCst)
                .then(|| self.source.draw_key()),
        };
        self.keys.lock().map_err(|_| poisoned())?.insert(tag, key);
        Ok(())
    }

    fn get_shared_secret(
        &self,
        tag: String,
        password: Option<KeyPassword>,
        peer_public_key: &PublicKey,
    ) -> Result<Vec<u8>, SecureHardwareError> {
        no_password(password);
        let peer =
            p256::PublicKey::from_sec1_bytes(peer_public_key.as_bytes()).map_err(|error| {
                SecureHardwareError::KeyWrongFormat {
                    reason: error.to_string(),
                }
            })?;
        self.with_key(&tag, |key| {
            Ok(
                p256::ecdh::diffie_hellman(key.agreement().to_nonzero_scalar(), peer.as_affine())
                    .raw_secret_bytes()
                    .to_vec(),
            )
        })
    }

    fn delete_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<(), SecureHardwareError> {
        no_password(password);
        check_tag(&tag)?;
        self.unlocked(&tag)?;
        self.keys.lock().map_err(|_| poisoned())?.remove(&tag);
        Ok(())
    }

    fn delete_ephemeral_keys(
        &self,
        prefix: EphemeralKeyPrefix,
        except: Vec<String>,
    ) -> Result<DeletedKeys, SecureHardwareError> {
        self.unlocked(&prefix.to_string())?;
        let mut keys = self.keys.lock().map_err(|_| poisoned())?;
        let tags = keys.keys().cloned().collect();
        delete_ephemeral_of(prefix, &except, tags, |tag| {
            keys.remove(tag);
            Ok(())
        })
    }

    fn is_secure_hardware_available(&self) -> Result<bool, SecureHardwareError> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::{VerifyingKey, signature::Verifier as _};

    // Scenario: a key made under a tag signs, and its public key verifies
    // the signature; a deleted key is gone.
    // Scenario: the phone it stands for is not unlocked since it started:
    // every key call tells it locked – never a key missing – and changes
    // nothing. Unlocked, the keys are the ones before.
    #[test]
    fn a_locked_phone_tells_it_and_changes_nothing() {
        let hardware = SoftwareSecureHardware::default();
        assert_eq!(hardware.generate_key_pair("kept".to_string(), None), Ok(()));
        let kept = hardware.get_public_key("kept".to_string(), None);
        hardware.set_locked(true);
        fn locked<T>(tag: &str) -> Result<T, SecureHardwareError> {
            Err(SecureHardwareError::Locked {
                tag: tag.to_string(),
                reason: "the phone is not unlocked since it started".to_string(),
            })
        }
        for tag in ["kept", "none"] {
            let tag = tag.to_string();
            assert_eq!(hardware.get_public_key(tag.clone(), None), locked(&tag));
            let agreement = hardware.get_agreement_public_key(tag.clone(), None);
            assert_eq!(agreement, locked(&tag));
            assert_eq!(hardware.sign(tag.clone(), None, vec![1]), locked(&tag));
            let peer = kept.clone().expect("a key");
            let shared = hardware.get_shared_secret(tag.clone(), None, &peer);
            assert_eq!(shared, locked(&tag));
            assert_eq!(hardware.generate_key_pair(tag.clone(), None), locked(&tag));
            assert_eq!(hardware.delete_key(tag.clone(), None), locked(&tag));
        }
        let prefix = EphemeralKeyPrefix::try_new("app.ephemeral.").expect("a prefix");
        let throwaway = hardware.delete_ephemeral_keys(prefix, vec![]);
        assert_eq!(throwaway, locked("app.ephemeral."));
        assert_eq!(hardware.is_secure_hardware_available(), Ok(false));

        hardware.set_locked(false);
        assert_eq!(hardware.get_public_key("kept".to_string(), None), kept);
        assert!(matches!(
            hardware.get_public_key("none".to_string(), None),
            Err(SecureHardwareError::KeyRetrieval { .. })
        ));
    }

    #[test]
    fn a_key_signs_and_its_public_key_verifies() {
        let hardware = SoftwareSecureHardware::default();
        hardware
            .generate_key_pair("device".to_string(), None)
            .expect("made");
        let public = hardware
            .get_public_key("device".to_string(), None)
            .expect("there");
        let signature = hardware
            .sign("device".to_string(), None, b"payload".to_vec())
            .expect("signed");
        let verifying = VerifyingKey::from_sec1_bytes(public.as_bytes()).expect("a key");
        let signature = Signature::from_der(&signature).expect("DER");
        assert!(verifying.verify(b"payload", &signature).is_ok());
        hardware
            .delete_key("device".to_string(), None)
            .expect("deleted");
        assert!(matches!(
            hardware.get_public_key("device".to_string(), None),
            Err(SecureHardwareError::KeyRetrieval { .. })
        ));
    }

    // Scenario: the keys of earlier runs go by their name; the one in use
    // and the device's stay and sign. Another app's store is another value:
    // a key of the same name there stays.
    #[test]
    fn the_throwaway_keys_go_the_one_in_use_and_the_devices_stay() {
        let prefix = EphemeralKeyPrefix::try_new("app.ephemeral.").expect("a prefix");
        let (hardware, other_app) = (
            SoftwareSecureHardware::default(),
            SoftwareSecureHardware::default(),
        );
        let tags = [
            "leaf_1",
            "app.ephemeral.1",
            "app.ephemeral.2",
            "app.ephemeral.3",
        ];
        for tag in tags {
            for store in [&hardware, &other_app] {
                store
                    .generate_key_pair(tag.to_string(), None)
                    .expect("made");
            }
        }
        let in_use = vec!["app.ephemeral.2".to_string()];
        assert_eq!(
            hardware.delete_ephemeral_keys(prefix, in_use.clone()),
            Ok(DeletedKeys {
                deleted: 2,
                left: 0
            })
        );
        for (tag, stays) in tags.into_iter().zip([true, false, true, false]) {
            let signed = hardware.sign(tag.to_string(), None, b"payload".to_vec());
            assert_eq!(signed.is_ok(), stays, "{tag}");
            let others = other_app.get_public_key(tag.to_string(), None);
            assert!(others.is_ok(), "{tag}");
        }
        assert_eq!(
            hardware.delete_ephemeral_keys(prefix, in_use),
            Ok(DeletedKeys::default())
        );
    }

    // Scenario: a tag that names no key on a phone names none here: what
    // ends as a second name does is refused by every call.
    #[test]
    fn a_second_name_is_no_tag() {
        let hardware = SoftwareSecureHardware::default();
        let tag = crate::stored_names::second_key("leaf_1");
        let refused = |answer: Result<(), SecureHardwareError>| {
            matches!(answer, Err(SecureHardwareError::TagWrongFormat { .. }))
        };
        hardware
            .generate_key_pair("peer".to_string(), None)
            .expect("made");
        let peer = hardware
            .get_public_key("peer".to_string(), None)
            .expect("there");
        assert!(refused(hardware.generate_key_pair(tag.clone(), None)));
        assert!(refused(
            hardware.get_public_key(tag.clone(), None).map(drop)
        ));
        assert!(refused(hardware.sign(tag.clone(), None, vec![1]).map(drop)));
        let shared = hardware.get_shared_secret(tag.clone(), None, &peer);
        assert!(refused(shared.map(drop)));
        assert!(refused(hardware.delete_key(tag, None)));
    }

    // Scenario: each key is drawn anew – under another tag, and under the
    // same one made again.
    #[test]
    fn no_two_keys_are_alike() {
        let hardware = SoftwareSecureHardware::default();
        let key_of = |tag: &str| {
            hardware
                .generate_key_pair(tag.to_string(), None)
                .expect("made");
            hardware
                .get_public_key(tag.to_string(), None)
                .expect("there")
        };
        let (first, other, again) = (key_of("a"), key_of("b"), key_of("a"));
        assert_ne!(first, other);
        assert_ne!(first, again);
    }

    // Scenario: a store made with a given generator draws its keys from
    // it: two stores on generators seeded alike make the same keys, the
    // signing and the agreeing one of a key made as Android below 12 makes
    // it too; another seed, other keys. A key so drawn signs and agrees as
    // any. Two stores on the system's generator make two keys.
    #[test]
    fn a_store_on_a_given_generator_makes_the_keys_it_draws() {
        use amboss_random::MockRandom;
        let keys_of = |seed: u64, separate: bool| {
            let store = SoftwareSecureHardware::drawing_from(MockRandom::seeded(seed));
            store.set_separate_agreement(separate);
            store
                .generate_key_pair("phone".to_string(), None)
                .expect("made");
            let public = store.get_public_key("phone".to_string(), None);
            let agreement = store.get_agreement_public_key("phone".to_string(), None);
            (store, public.expect("there"), agreement.expect("there"))
        };
        let (store, public, agreement) = keys_of(1, false);
        assert_eq!(public, agreement);
        assert_eq!(keys_of(1, false).1, public);
        assert_ne!(keys_of(2, false).1, public);
        let (_, two_public, two_agreement) = keys_of(1, true);
        assert_eq!(two_public, public, "the signing key is drawn first");
        assert_ne!(two_agreement, two_public);
        assert_eq!(keys_of(1, true).2, two_agreement);

        let signature = store
            .sign("phone".to_string(), None, b"payload".to_vec())
            .expect("signed");
        let signature = Signature::from_der(&signature).expect("DER");
        let verifying = VerifyingKey::from_sec1_bytes(public.as_bytes()).expect("a key");
        assert!(verifying.verify(b"payload", &signature).is_ok());
        let other = SoftwareSecureHardware::default();
        other
            .generate_key_pair("peer".to_string(), None)
            .expect("made");
        let peer = other
            .get_public_key("peer".to_string(), None)
            .expect("there");
        assert_eq!(
            store.get_shared_secret("phone".to_string(), None, &peer),
            other.get_shared_secret("peer".to_string(), None, &public)
        );

        let system_key = || {
            let store = SoftwareSecureHardware::default();
            store
                .generate_key_pair("phone".to_string(), None)
                .expect("made");
            store
                .get_public_key("phone".to_string(), None)
                .expect("there")
        };
        assert_ne!(system_key(), system_key());
    }

    // Scenario: a key made as Android below 12 makes one is two: it signs
    // under its public key and agrees under another. A phone of one key and
    // a phone of two agree on one secret, each with the other's agreement
    // key; the public key of the two agrees on nothing with it. The keys
    // made before the switch stay one, the agreement key their key.
    #[test]
    fn a_key_made_below_android_12_agrees_under_a_key_of_its_own() {
        let (old, new) = (
            SoftwareSecureHardware::default(),
            SoftwareSecureHardware::default(),
        );
        old.generate_key_pair("before".to_string(), None)
            .expect("made");
        old.set_separate_agreement(true);
        for (store, tag) in [(&old, "phone"), (&new, "phone")] {
            store
                .generate_key_pair(tag.to_string(), None)
                .expect("made");
        }
        let public = |store: &SoftwareSecureHardware, tag: &str| {
            store.get_public_key(tag.to_string(), None).expect("there")
        };
        let agreement = |store: &SoftwareSecureHardware, tag: &str| {
            store
                .get_agreement_public_key(tag.to_string(), None)
                .expect("there")
        };
        assert_ne!(public(&old, "phone"), agreement(&old, "phone"));
        assert_eq!(public(&old, "before"), agreement(&old, "before"));
        assert_eq!(public(&new, "phone"), agreement(&new, "phone"));

        let signature = old
            .sign("phone".to_string(), None, b"payload".to_vec())
            .expect("signed");
        let signature = Signature::from_der(&signature).expect("DER");
        let verifies = |key: PublicKey| {
            VerifyingKey::from_sec1_bytes(key.as_bytes())
                .expect("a key")
                .verify(b"payload", &signature)
                .is_ok()
        };
        assert!(verifies(public(&old, "phone")));
        assert!(!verifies(agreement(&old, "phone")));

        let shared = |store: &SoftwareSecureHardware, peer: &PublicKey| {
            store
                .get_shared_secret("phone".to_string(), None, peer)
                .expect("agreed")
        };
        let agreed = shared(&old, &agreement(&new, "phone"));
        assert_eq!(agreed, shared(&new, &agreement(&old, "phone")));
        assert_ne!(agreed, shared(&new, &public(&old, "phone")));
    }

    // Scenario: two devices agree on one ECDH secret, each with its own
    // key and the other's public key.
    #[test]
    fn ecdh_agrees_both_ways() {
        let (alice, bob) = (
            SoftwareSecureHardware::default(),
            SoftwareSecureHardware::default(),
        );
        alice
            .generate_key_pair("a".to_string(), None)
            .expect("made");
        bob.generate_key_pair("b".to_string(), None).expect("made");
        let alice_public = alice.get_public_key("a".to_string(), None).expect("there");
        let bob_public = bob.get_public_key("b".to_string(), None).expect("there");
        assert_eq!(
            alice.get_shared_secret("a".to_string(), None, &bob_public),
            bob.get_shared_secret("b".to_string(), None, &alice_public)
        );
    }
}
