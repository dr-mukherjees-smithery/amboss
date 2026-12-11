use amboss_generator::{capability, effect};
use base64::Engine;
use p256::EncodedPoint;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use thiserror::Error;

/// A P-256 public key as a compressed SEC1 point — the key type the secure
/// hardware hands out and every Amboss key operation speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey {
    pub bytes: [u8; 33],
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PublicKeyError {
    #[error("a compressed P-256 public key has 33 bytes, got {0}")]
    WrongLength(usize),
    #[error("a compressed P-256 public key starts with 0x02 or 0x03, got 0x{0:02X}")]
    NotCompressed(u8),
    #[error("not a SEC1 P-256 point: {0}")]
    NotSec1(String),
    #[error("not URL-safe base64 without padding: {0}")]
    NotBase64(String),
}

impl Default for PublicKey {
    fn default() -> Self {
        Self { bytes: [0u8; 33] }
    }
}

impl PublicKey {
    /// A compressed (33 bytes) or uncompressed (65 bytes) SEC1 point, kept
    /// compressed.
    pub fn from_sec1_bytes(sec1: &[u8]) -> Result<Self, PublicKeyError> {
        let point = EncodedPoint::from_bytes(sec1)
            .map_err(|error| PublicKeyError::NotSec1(error.to_string()))?;
        Self::try_new_from_slice(point.compress().as_bytes())
    }

    pub fn try_new_from_slice(compressed: &[u8]) -> Result<Self, PublicKeyError> {
        Self::try_new(compressed.to_vec())
    }

    pub fn try_new(compressed: Vec<u8>) -> Result<Self, PublicKeyError> {
        let bytes: [u8; 33] = compressed
            .as_slice()
            .try_into()
            .map_err(|_| PublicKeyError::WrongLength(compressed.len()))?;
        match bytes {
            [0x02 | 0x03, ..] => EncodedPoint::from_bytes(bytes)
                .map(|_| Self { bytes })
                .map_err(|error| PublicKeyError::NotSec1(error.to_string())),
            [first, ..] => Err(PublicKeyError::NotCompressed(first)),
        }
    }

    pub fn try_from_base64(public_key_base64: &str) -> Result<Self, PublicKeyError> {
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(public_key_base64)
            .map_err(|error| PublicKeyError::NotBase64(error.to_string()))?;
        Self::try_new(bytes)
    }

    pub fn as_base64(&self) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 33] {
        &self.bytes
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_base64().fmt(f)
    }
}

impl Serialize for PublicKey {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_bytes(&self.bytes)
    }
}

impl<'de> Deserialize<'de> for PublicKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct Bytes33Visitor;

        impl serde::de::Visitor<'_> for Bytes33Visitor {
            type Value = PublicKey;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "33 bytes (compressed P-256 SEC1 point)")
            }

            fn visit_bytes<E>(self, v: &[u8]) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                PublicKey::try_new_from_slice(v).map_err(E::custom)
            }

            fn visit_byte_buf<E>(self, v: Vec<u8>) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                PublicKey::try_new(v).map_err(E::custom)
            }
        }

        deserializer.deserialize_bytes(Bytes33Visitor)
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecureHardwareError {
    #[error("Failed to generate keypair: {0}")]
    KeyGeneration(String),
    #[error("Failed to derive shared secret: {0}")]
    SharedSecretGeneration(String),
    #[error("Failed to retrieve key '{tag}': {reason}")]
    KeyRetrieval { tag: String, reason: String },
    /// The phone is not unlocked since it started – or, for a key made
    /// before keys were usable after the first unlock, it is locked now: the
    /// key store cannot be read, so whether a key stands under `tag` cannot be
    /// told. Nothing was made or deleted; asked again after the unlock, it
    /// answers. Never a key missing ([`Self::KeyRetrieval`]).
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
    #[error("Underlying API call failed: {0}")]
    ApiCall(String),
}

impl From<PublicKeyError> for SecureHardwareError {
    fn from(error: PublicKeyError) -> Self {
        Self::KeyWrongFormat {
            reason: error.to_string(),
        }
    }
}

/// Whether `tag` can name a key: what ends with `.secure_hardware.second` is
/// the second name of another tag's key ([`crate::stored_names::second_key`]),
/// and one with a zero byte is told by no platform.
///
/// # Errors
/// `TagWrongFormat`: every call of [`SecureHardware`] refuses such a tag.
pub fn check_tag(tag: &str) -> Result<(), SecureHardwareError> {
    let reason = if tag.ends_with(crate::stored_names::SECOND_KEY) {
        "it ends as the second name of a key does"
    } else if tag.contains('\0') {
        "it holds a zero byte"
    } else {
        return Ok(());
    };
    Err(SecureHardwareError::TagWrongFormat {
        tag: tag.to_string(),
        reason: reason.to_string(),
    })
}

/// A password a hardware key would be locked with. Passwords are not
/// implemented yet: the type has no values, so where one is asked for only
/// `None` compiles — a password is never silently ignored. Implementing it
/// is a decision per platform: iOS can lock a Secure Enclave key with an
/// application password, Android's Keystore has none (only "user
/// authentication required").
///
/// ```compile_fail
/// let password: Option<amboss_secure_hardware::KeyPassword> =
///     Some(amboss_secure_hardware::KeyPassword::from("secret"));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyPassword {}

/// What the tags of an app's throwaway keys begin with: a name of the app's
/// and the word `ephemeral` (`app.ephemeral.`). Keys are deleted by it many
/// at once, so it is no free text: it is written in the app's code, checked
/// while that compiles, and nothing without the word is one – no empty text,
/// no name of the app alone. A key that is to stay, the device's before all,
/// is out of its reach as long as the app does not name it so.
///
/// ```
/// use amboss_secure_hardware::EphemeralKeyPrefix;
///
/// const ON_AIR: EphemeralKeyPrefix = match EphemeralKeyPrefix::try_new("app.ephemeral.") {
///     Ok(prefix) => prefix,
///     Err(_) => panic!("no prefix of throwaway keys"),
/// };
/// assert!(ON_AIR.begins(&format!("{ON_AIR}00ab")));
/// ```
///
/// One made of a text computed while the app runs does not compile; read
/// back – with the call it was an argument of – it is checked the same.
///
/// ```compile_fail,E0716
/// use amboss_secure_hardware::EphemeralKeyPrefix;
///
/// let name = "app".to_string();
/// let made = EphemeralKeyPrefix::try_new(&format!("{name}.ephemeral."));
/// assert!(made.is_ok());
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct EphemeralKeyPrefix {
    /// The text, zero bytes after it.
    padded: [u8; MOST_PREFIX_BYTES],
    len: usize,
}

const MOST_PREFIX_BYTES: usize = 128;

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum EphemeralKeyPrefixError {
    #[error("a prefix of throwaway keys is empty")]
    Empty,
    #[error("a prefix of throwaway keys ends with `.ephemeral.`")]
    NotEphemeral,
    #[error("a prefix of throwaway keys begins with the app's name: `app.ephemeral.`")]
    NoName,
    #[error("a segment of the name is empty: two dots in a row, or a dot at its begin")]
    EmptySegment,
    #[error("the name holds a character other than `a`-`z`, `0`-`9`, `_`, `-` and `.`")]
    InvalidCharacter,
    #[error("a prefix of throwaway keys has 128 bytes at most")]
    TooLong,
}

impl EphemeralKeyPrefix {
    /// `<name>.ephemeral.`, the name of dot-separated segments of
    /// `[a-z0-9_-]+`, 128 bytes in all at most. A `const fn`, for a `const`
    /// of the app.
    pub const fn try_new(prefix: &'static str) -> Result<Self, EphemeralKeyPrefixError> {
        Self::checked(prefix.as_bytes())
    }

    const fn checked(prefix: &[u8]) -> Result<Self, EphemeralKeyPrefixError> {
        let name = match prefix {
            [] => Err(EphemeralKeyPrefixError::Empty),
            [
                name @ ..,
                b'.',
                b'e',
                b'p',
                b'h',
                b'e',
                b'm',
                b'e',
                b'r',
                b'a',
                b'l',
                b'.',
            ] => check_name(name, 0),
            _ => Err(EphemeralKeyPrefixError::NotEphemeral),
        };
        if let Err(error) = name {
            return Err(error);
        }
        if prefix.len() > MOST_PREFIX_BYTES {
            return Err(EphemeralKeyPrefixError::TooLong);
        }
        let mut padded = [0; MOST_PREFIX_BYTES];
        let (text, _) = padded.split_at_mut(prefix.len());
        text.copy_from_slice(prefix);
        Ok(Self {
            padded,
            len: prefix.len(),
        })
    }

    /// The text. Never less of it: what is shorter begins more tags.
    fn text(&self) -> &[u8] {
        self.padded.get(..self.len).unwrap_or(&self.padded)
    }

    /// Whether the key `tag` names is one of them.
    pub fn begins(&self, tag: &str) -> bool {
        tag.as_bytes().starts_with(self.text())
    }
}

/// `in_segment`: how many characters of the segment were read.
const fn check_name(rest: &[u8], in_segment: usize) -> Result<(), EphemeralKeyPrefixError> {
    match (rest, in_segment) {
        ([], 0) => Err(EphemeralKeyPrefixError::NoName),
        ([], _) => Ok(()),
        ([b'.', ..], 0) => Err(EphemeralKeyPrefixError::EmptySegment),
        ([b'.'], _) => Err(EphemeralKeyPrefixError::EmptySegment),
        ([b'.', tail @ ..], _) => check_name(tail, 0),
        ([b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-', tail @ ..], read) => check_name(tail, read + 1),
        _ => Err(EphemeralKeyPrefixError::InvalidCharacter),
    }
}

impl fmt::Display for EphemeralKeyPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(self.text()))
    }
}

impl fmt::Debug for EphemeralKeyPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EphemeralKeyPrefix({self})")
    }
}

impl Serialize for EphemeralKeyPrefix {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for EphemeralKeyPrefix {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let prefix = String::deserialize(deserializer)?;
        Self::checked(prefix.as_bytes()).map_err(serde::de::Error::custom)
    }
}

/// How many keys one call deletes at most
/// ([`SecureHardware::delete_ephemeral_keys`]): a phone may hold one per
/// start of a year, and the call may be made under the models' locks.
pub const MOST_KEYS_DELETED: usize = 32;

/// What a call that deletes throwaway keys did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedKeys {
    pub deleted: u32,
    /// Those it left for the next call, [`MOST_KEYS_DELETED`] being deleted.
    pub left: u32,
}

/// The device's key store: keys addressed by a tag, whose private half
/// never leaves the chip — the Secure Enclave on iOS, StrongBox or the
/// Keystore's TEE on Android. Below Android 12 the Keystore cannot do ECDH:
/// a key made there signs in the TEE and agrees with a software key of its
/// own ([`Self::get_agreement_public_key`]). Every call is a fast platform
/// call, apart from what a lock screen may ask.
#[capability]
pub trait SecureHardware {
    /// The public key of the key under `tag` – the one its signatures
    /// verify under.
    #[effect(inline)]
    fn get_public_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, SecureHardwareError>;
    /// The public key a peer agrees a secret with the key under `tag` by
    /// ([`Self::get_shared_secret`]): the tag's own public key
    /// ([`Self::get_public_key`]) everywhere but on Android below 12. There
    /// the Keystore signs but agrees on nothing, so a key made there is two
    /// under the one tag: one in the TEE (or StrongBox) that signs, and a
    /// software key – wrapped by a Keystore key at rest – that agrees. A
    /// pair an older Amboss made wholly in software stays as it is: it
    /// signs and agrees, its agreement key is its key.
    ///
    /// # Errors
    /// As [`Self::get_public_key`].
    #[effect(inline)]
    fn get_agreement_public_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<PublicKey, SecureHardwareError>;
    #[effect(inline)]
    fn sign(
        &self,
        tag: String,
        password: Option<KeyPassword>,
        data: Vec<u8>,
    ) -> Result<Vec<u8>, SecureHardwareError>;
    /// Makes a new key for `tag`, in place of one it has. That is deleted
    /// once the new one stands, and nothing before: killed in between, or
    /// refused, what `tag` names is the old key or the new one, whole – an
    /// answer means the new one, with none beside it.
    ///
    /// # Errors
    /// `KeyGeneration`: ask which key is there. `TagWrongFormat`: a tag no
    /// key can have ([`check_tag`]).
    #[effect(action)]
    fn generate_key_pair(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<(), SecureHardwareError>;
    /// The raw ECDH secret of the key under `tag` with `peer_public_key` –
    /// the agreement key's ([`Self::get_agreement_public_key`]).
    #[effect(inline)]
    fn get_shared_secret(
        &self,
        tag: String,
        password: Option<KeyPassword>,
        peer_public_key: &PublicKey,
    ) -> Result<Vec<u8>, SecureHardwareError>;
    /// Deletes the key of `tag`; none there counts as deleted. Killed in
    /// between, or refused, the key is there, whole, or there is none.
    #[effect(write)]
    fn delete_key(
        &self,
        tag: String,
        password: Option<KeyPassword>,
    ) -> Result<(), SecureHardwareError>;
    /// Deletes the keys whose tag begins with `prefix`, but those `except`
    /// names – the one in use –: [`MOST_KEYS_DELETED`] at most, by their
    /// tags' order, the answer says how many are left. Key pairs alone, and
    /// none of another app: on iOS those of the access group this app's keys
    /// are made in – an app that makes them in a group it shares tells its
    /// own by the prefix –, on Android those of its Keystore and the
    /// software keys of its app id.
    ///
    /// # Errors
    /// `KeyDeletion` naming the first key the store refuses to delete: the
    /// others are deleted all the same.
    #[effect(write)]
    fn delete_ephemeral_keys(
        &self,
        prefix: EphemeralKeyPrefix,
        except: Vec<String>,
    ) -> Result<DeletedKeys, SecureHardwareError>;
    /// Whether keys made now sign in hardware – the Secure Enclave, the
    /// Keystore's TEE or StrongBox. Below Android 12 they do, and agree in
    /// software ([`Self::get_agreement_public_key`]).
    #[effect(inline)]
    fn is_secure_hardware_available(&self) -> Result<bool, SecureHardwareError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    const GENERATOR: [u8; 33] = [
        0x03, 0x6b, 0x17, 0xd1, 0xf2, 0xe1, 0x2c, 0x42, 0x47, 0xf8, 0xbc, 0xe6, 0xe5, 0x63, 0xa4,
        0x40, 0xf2, 0x77, 0x03, 0x7d, 0x81, 0x2d, 0xeb, 0x33, 0xa0, 0xf4, 0xa1, 0x39, 0x45, 0xd8,
        0x98, 0xc2, 0x96,
    ];

    // Scenario: P-256's base point, compressed, is a public key; it reads
    // back through base64 and serde unchanged.
    #[test]
    fn a_compressed_point_is_a_key_and_round_trips() {
        let key = PublicKey::try_new(GENERATOR.to_vec()).expect("the base point");
        assert_eq!(PublicKey::try_from_base64(&key.as_base64()), Ok(key));
        let encoded =
            bincode::serde::encode_to_vec(key, bincode::config::standard()).expect("encodes");
        let (decoded, _): (PublicKey, usize) =
            bincode::serde::decode_from_slice(&encoded, bincode::config::standard())
                .expect("decodes");
        assert_eq!(decoded, key);
    }

    // Scenario: a wrong length, an uncompressed prefix and bad base64 are
    // each refused with their reason.
    #[test]
    fn what_is_no_compressed_key_is_refused() {
        assert_eq!(
            PublicKey::try_new(vec![0x02; 32]),
            Err(PublicKeyError::WrongLength(32))
        );
        let mut uncompressed_prefix = GENERATOR;
        uncompressed_prefix[0] = 0x04;
        assert_eq!(
            PublicKey::try_new(uncompressed_prefix.to_vec()),
            Err(PublicKeyError::NotCompressed(0x04))
        );
        assert!(matches!(
            PublicKey::try_from_base64("not base64!"),
            Err(PublicKeyError::NotBase64(_))
        ));
    }

    // Scenario: a tag that reads as another's second name, or that no
    // platform can tell, names no key; every other text does.
    #[test]
    fn a_tag_is_no_other_tags_second_name() {
        for tag in [
            "",
            "leaf_1",
            "app.ephemeral.00ab",
            "\u{fc}",
            ".secure_hardware.secon",
            "leaf_1.secure_hardware.second.",
            "leaf_1.secure_hardware.seconds",
        ] {
            assert_eq!(check_tag(tag), Ok(()), "{tag}");
        }
        let second = crate::stored_names::second_key("leaf_1");
        for tag in [second.as_str(), ".secure_hardware.second", "a\0b", "\0"] {
            assert!(
                matches!(
                    check_tag(tag),
                    Err(SecureHardwareError::TagWrongFormat { tag: told, .. }) if told == tag
                ),
                "{tag}"
            );
        }
    }

    /// What of `value`'s bytes is read as a prefix.
    fn read_back(value: &impl Serialize) -> Option<EphemeralKeyPrefix> {
        let config = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(value, config).expect("written");
        let read = bincode::serde::decode_from_slice(&bytes, config);
        read.ok().map(|(prefix, _)| prefix)
    }

    // Scenario: the app's name and the word `ephemeral` make a prefix of
    // throwaway keys; it begins their tags, and no other. Whatever could
    // reach further is none: an empty text, the app's name alone, the word
    // alone, a name that is none.
    #[test]
    fn only_the_apps_throwaway_keys_have_a_prefix() {
        for prefix in [
            "app.ephemeral.",
            "app.example.ephemeral.",
            "my_app-2.ephemeral.",
        ] {
            let made = EphemeralKeyPrefix::try_new(prefix).expect("a prefix");
            assert_eq!(made.to_string(), prefix);
            assert_eq!(format!("{made:?}"), format!("EphemeralKeyPrefix({prefix})"));
            assert_eq!(read_back(&made), Some(made));
            assert_eq!(read_back(&prefix), Some(made));
            assert!(made.begins(&format!("{prefix}00ab")));
            assert!(made.begins(prefix));
            for other in [
                "",
                "leaf_1",
                "app.",
                "app.ephemeral",
                "app.device.1",
                "ephemeral.",
            ] {
                assert!(!made.begins(other), "{prefix} {other}");
            }
        }
        use EphemeralKeyPrefixError as Error;
        for (prefix, error) in [
            ("", Error::Empty),
            ("app.", Error::NotEphemeral),
            ("app.ephemeral", Error::NotEphemeral),
            ("app.device.", Error::NotEphemeral),
            ("app.ephemeral.device.", Error::NotEphemeral),
            ("appephemeral.", Error::NotEphemeral),
            ("app.Ephemeral.", Error::NotEphemeral),
            ("ephemeral.", Error::NotEphemeral),
            (".", Error::NotEphemeral),
            (".ephemeral.", Error::NoName),
            ("..ephemeral.", Error::EmptySegment),
            (".app.ephemeral.", Error::EmptySegment),
            ("app..ephemeral.", Error::EmptySegment),
            ("app..x.ephemeral.", Error::EmptySegment),
            ("App.ephemeral.", Error::InvalidCharacter),
            ("a b.ephemeral.", Error::InvalidCharacter),
            ("\u{fc}.ephemeral.", Error::InvalidCharacter),
            ("a\0b.ephemeral.", Error::InvalidCharacter),
        ] {
            assert_eq!(EphemeralKeyPrefix::try_new(prefix), Err(error), "{prefix}");
            assert_eq!(read_back(&prefix), None, "{prefix}");
        }
        let longest = format!("{}.ephemeral.", "a".repeat(117)).leak();
        assert!(EphemeralKeyPrefix::try_new(longest).is_ok_and(|made| made.begins(longest)));
        let longer = format!("{}.ephemeral.", "a".repeat(118)).leak();
        assert_eq!(EphemeralKeyPrefix::try_new(longer), Err(Error::TooLong));
    }

    // Scenario: an uncompressed SEC1 point is kept compressed.
    #[test]
    fn an_uncompressed_point_is_kept_compressed() {
        let key = PublicKey::try_new(GENERATOR.to_vec()).expect("the base point");
        let point = p256::PublicKey::from_sec1_bytes(&GENERATOR).expect("a point");
        let uncompressed =
            p256::elliptic_curve::sec1::ToEncodedPoint::to_encoded_point(&point, false);
        assert_eq!(PublicKey::from_sec1_bytes(uncompressed.as_bytes()), Ok(key));
    }
}
