//! P-256 keys in the Android Keystore — StrongBox where the phone has one,
//! else the TEE; below Android 12 the Keystore key signs and a software key
//! of the same tag, wrapped by a Keystore key, agrees
//! (`ch.smithery.amboss.securehardware.StrongBox`, `SoftwareKeys`). By tag;
//! public keys come back as uncompressed SEC1. The software keys are stored
//! under `keys` (SharedPreferences), wrapped by the Keystore key `wrap`
//! ([`crate::stored_names`]).

use jni::JNIEnv;
use jni::objects::{GlobalRef, JValue};
use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jbytearray_from_slice, jvalue_to_bool,
    jvalue_to_opt_vec_u8, jvalue_to_unit, jvalue_to_vec_u8, with_class,
};

use crate::EphemeralKeyPrefix;
use crate::ephemeral_keys::{listed, refusals_of, tags_of};
use crate::key_names::{NamedKeys, StoreError};

/// Kotlin's typed failure `LOCKED` – the phone not unlocked since it
/// started – is a locked store; anything else a failure.
impl From<JniError> for StoreError {
    fn from(error: JniError) -> Self {
        match error {
            JniError::Failure { code, msg } => StoreError::typed(i64::from(code), msg),
            other => StoreError::Failed(other.to_string()),
        }
    }
}

static STRONGBOX_CLASS: OnceLock<GlobalRef> = OnceLock::new();

pub fn init(env: &mut JNIEnv) {
    cache_class(
        env,
        &STRONGBOX_CLASS,
        "ch/smithery/amboss/securehardware/StrongBox",
    );
}

/// Makes a new key under `tag`, refused where one stands; its public key.
fn generate_key_pair(keys: &str, wrap: &str, tag: &str) -> Result<Vec<u8>, JniError> {
    with_class(&STRONGBOX_CLASS, |env, class| {
        let (keys, wrap, tag) = (
            new_string(env, keys)?,
            new_string(env, wrap)?,
            new_string(env, tag)?,
        );
        call_static_java_method(
            env,
            class,
            "generateKeyPair",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)[B",
            &[
                JValue::Object(&keys),
                JValue::Object(&wrap),
                JValue::Object(&tag),
            ],
            jvalue_to_vec_u8,
        )
    })
}

/// The public key under `tag`; `None` when there is no key.
pub fn public_key(keys: &str, wrap: &str, tag: &str) -> Result<Option<Vec<u8>>, JniError> {
    with_class(&STRONGBOX_CLASS, |env, class| {
        let (keys, wrap, tag) = (
            new_string(env, keys)?,
            new_string(env, wrap)?,
            new_string(env, tag)?,
        );
        call_static_java_method(
            env,
            class,
            "getPublicKey",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)[B",
            &[
                JValue::Object(&keys),
                JValue::Object(&wrap),
                JValue::Object(&tag),
            ],
            jvalue_to_opt_vec_u8,
        )
    })
}

/// The public key peers agree with the key under `tag` by: below Android 12
/// its software agreement key; `None` when there is no key.
pub fn agreement_public_key(
    keys: &str,
    wrap: &str,
    tag: &str,
) -> Result<Option<Vec<u8>>, JniError> {
    with_class(&STRONGBOX_CLASS, |env, class| {
        let (keys, wrap, tag) = (
            new_string(env, keys)?,
            new_string(env, wrap)?,
            new_string(env, tag)?,
        );
        call_static_java_method(
            env,
            class,
            "getAgreementPublicKey",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)[B",
            &[
                JValue::Object(&keys),
                JValue::Object(&wrap),
                JValue::Object(&tag),
            ],
            jvalue_to_opt_vec_u8,
        )
    })
}

/// Whether a key stands under `tag` in one of the backends.
fn stands(keys: &str, tag: &str) -> Result<bool, JniError> {
    with_class(&STRONGBOX_CLASS, |env, class| {
        let (keys, tag) = (new_string(env, keys)?, new_string(env, tag)?);
        call_static_java_method(
            env,
            class,
            "keyStands",
            "(Ljava/lang/String;Ljava/lang/String;)Z",
            &[JValue::Object(&keys), JValue::Object(&tag)],
            jvalue_to_bool,
        )
    })
}

/// An ECDSA P-256 / SHA-256 signature of `payload`, DER encoded; `None` when
/// there is no key.
pub fn sign(
    keys: &str,
    wrap: &str,
    tag: &str,
    payload: &[u8],
) -> Result<Option<Vec<u8>>, JniError> {
    with_class(&STRONGBOX_CLASS, |env, class| {
        let (keys, wrap, tag) = (
            new_string(env, keys)?,
            new_string(env, wrap)?,
            new_string(env, tag)?,
        );
        let payload = jbytearray_from_slice(env, payload)?;
        call_static_java_method(
            env,
            class,
            "sign",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;[B)[B",
            &[
                JValue::Object(&keys),
                JValue::Object(&wrap),
                JValue::Object(&tag),
                JValue::Object(&payload),
            ],
            jvalue_to_opt_vec_u8,
        )
    })
}

/// The raw ECDH secret with `peer`, an uncompressed SEC1 key; `None` when
/// there is no key.
pub fn shared_secret(
    keys: &str,
    wrap: &str,
    tag: &str,
    peer: &[u8],
) -> Result<Option<Vec<u8>>, JniError> {
    with_class(&STRONGBOX_CLASS, |env, class| {
        let (keys, wrap, tag) = (
            new_string(env, keys)?,
            new_string(env, wrap)?,
            new_string(env, tag)?,
        );
        let peer = jbytearray_from_slice(env, peer)?;
        call_static_java_method(
            env,
            class,
            "getSharedSecret",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;[B)[B",
            &[
                JValue::Object(&keys),
                JValue::Object(&wrap),
                JValue::Object(&tag),
                JValue::Object(&peer),
            ],
            jvalue_to_opt_vec_u8,
        )
    })
}

/// Deletes the keys under `tags` – a list as [`tags_beginning_with`]
/// answers one – in both backends, the software keys in one write; the
/// refused ones and why, each ended by a zero byte.
fn delete_keys(keys: &str, tags: &[u8]) -> Result<Vec<u8>, JniError> {
    with_class(&STRONGBOX_CLASS, |env, class| {
        let keys = new_string(env, keys)?;
        let tags = jbytearray_from_slice(env, tags)?;
        call_static_java_method(
            env,
            class,
            "deleteKeys",
            "(Ljava/lang/String;[B)[B",
            &[JValue::Object(&keys), JValue::Object(&tags)],
            jvalue_to_vec_u8,
        )
    })
}

/// Deletes the key under `tag` in both backends.
pub fn delete_key(keys: &str, wrap: &str, tag: &str) -> Result<(), JniError> {
    with_class(&STRONGBOX_CLASS, |env, class| {
        let (keys, wrap, tag) = (
            new_string(env, keys)?,
            new_string(env, wrap)?,
            new_string(env, tag)?,
        );
        call_static_java_method(
            env,
            class,
            "deleteKey",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(&keys),
                JValue::Object(&wrap),
                JValue::Object(&tag),
            ],
            jvalue_to_unit,
        )
    })
}

/// The tags of the key pairs that begin with `prefix`, in both backends,
/// each ended by a zero byte.
fn tags_beginning_with(keys: &str, prefix: &str) -> Result<Vec<u8>, JniError> {
    with_class(&STRONGBOX_CLASS, |env, class| {
        let (keys, prefix) = (new_string(env, keys)?, new_string(env, prefix)?);
        call_static_java_method(
            env,
            class,
            "tagsBeginningWith",
            "(Ljava/lang/String;Ljava/lang/String;)[B",
            &[JValue::Object(&keys), JValue::Object(&prefix)],
            jvalue_to_vec_u8,
        )
    })
}

/// Whether keys made now sign in hardware (TEE or StrongBox).
pub fn is_hardware_backed(keys: &str, wrap: &str) -> Result<bool, JniError> {
    with_class(&STRONGBOX_CLASS, |env, class| {
        let (keys, wrap) = (new_string(env, keys)?, new_string(env, wrap)?);
        call_static_java_method(
            env,
            class,
            "isStrongBoxAvailable",
            "(Ljava/lang/String;Ljava/lang/String;)Z",
            &[JValue::Object(&keys), JValue::Object(&wrap)],
            jvalue_to_bool,
        )
    })
}

/// The keys of this app, in both backends.
pub struct PhoneKeys<'a> {
    pub keys: &'a str,
    pub wrap: &'a str,
}

impl NamedKeys for PhoneKeys<'_> {
    fn stands(&self, name: &str) -> Result<bool, StoreError> {
        Ok(stands(self.keys, name)?)
    }

    fn make(&self, name: &str) -> Result<(), StoreError> {
        generate_key_pair(self.keys, self.wrap, name)?;
        Ok(())
    }

    fn delete(&self, names: &[String]) -> Vec<(String, StoreError)> {
        if names.is_empty() {
            return Vec::new();
        }
        let refused = |listed: Vec<(String, String)>| {
            let failed = |(name, why)| (name, StoreError::Failed(why));
            listed.into_iter().map(failed).collect()
        };
        delete_keys(self.keys, &listed(names))
            .map_err(StoreError::from)
            .and_then(|answer| refusals_of(&answer).map_err(StoreError::Failed))
            .map(refused)
            .unwrap_or_else(|why| {
                names
                    .iter()
                    .map(|name| (name.clone(), why.clone()))
                    .collect()
            })
    }

    fn names(&self, prefix: EphemeralKeyPrefix) -> Result<Vec<String>, StoreError> {
        let listed = tags_beginning_with(self.keys, &prefix.to_string())?;
        tags_of(&listed).map_err(StoreError::Failed)
    }
}

fn new_string<'a>(env: &mut JNIEnv<'a>, text: &str) -> Result<jni::objects::JString<'a>, JniError> {
    env.new_string(text)
        .map_err(|e| JniError::JniCall(e.to_string()))
}
