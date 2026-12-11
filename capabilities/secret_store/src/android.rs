//! The secrets kept on this phone alone, the presence check and the screen
//! lock (`ch.smithery.amboss.secretstore.SecretStore`). The files live in
//! the directory Rust names ([`crate::stored_names`]), under the app's
//! no-backup files; a second beside it is where one is written before it
//! replaces another.

use jni::JNIEnv;
use jni::objects::{GlobalRef, JValue};
use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jbytearray_from_slice, jvalue_to_bool,
    jvalue_to_opt_vec_u8, jvalue_to_unit, with_class,
};

static SECRET_STORE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

pub fn init(env: &mut JNIEnv) {
    cache_class(
        env,
        &SECRET_STORE_CLASS,
        "ch/smithery/amboss/secretstore/SecretStore",
    );
}

/// Stores `bytes` under `name` in `home`, under the app's no-backup files,
/// written whole in `aside` first.
pub fn device_put(home: &str, aside: &str, name: &str, bytes: &[u8]) -> Result<(), JniError> {
    with_class(&SECRET_STORE_CLASS, |env, class| {
        let (home, aside, name) = (
            new_string(env, home)?,
            new_string(env, aside)?,
            new_string(env, name)?,
        );
        let bytes = jbytearray_from_slice(env, bytes)?;
        call_static_java_method(
            env,
            class,
            "devicePut",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;[B)V",
            &[
                JValue::Object(&home),
                JValue::Object(&aside),
                JValue::Object(&name),
                JValue::Object(&bytes),
            ],
            jvalue_to_unit,
        )
    })
}

/// What is stored under `name` in `home`; `None` when nothing is.
pub fn device_get(home: &str, aside: &str, name: &str) -> Result<Option<Vec<u8>>, JniError> {
    with_class(&SECRET_STORE_CLASS, |env, class| {
        let (home, aside, name) = (
            new_string(env, home)?,
            new_string(env, aside)?,
            new_string(env, name)?,
        );
        call_static_java_method(
            env,
            class,
            "deviceGet",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)[B",
            &[
                JValue::Object(&home),
                JValue::Object(&aside),
                JValue::Object(&name),
            ],
            jvalue_to_opt_vec_u8,
        )
    })
}

/// Deletes what is stored under `name` in `home`; nothing there counts as
/// deleted.
pub fn device_delete(home: &str, aside: &str, name: &str) -> Result<(), JniError> {
    with_class(&SECRET_STORE_CLASS, |env, class| {
        let (home, aside, name) = (
            new_string(env, home)?,
            new_string(env, aside)?,
            new_string(env, name)?,
        );
        call_static_java_method(
            env,
            class,
            "deviceDelete",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(&home),
                JValue::Object(&aside),
                JValue::Object(&name),
            ],
            jvalue_to_unit,
        )
    })
}

/// Whether the device has a screen lock.
pub fn is_device_secure() -> Result<bool, JniError> {
    with_class(&SECRET_STORE_CLASS, |env, class| {
        call_static_java_method(env, class, "isDeviceSecure", "()Z", &[], jvalue_to_bool)
    })
}

/// Asks the device owner to prove presence; `false` = declined. Blocks
/// until the user answered.
pub fn require_user_presence(reason: &str) -> Result<bool, JniError> {
    with_class(&SECRET_STORE_CLASS, |env, class| {
        let reason = new_string(env, reason)?;
        call_static_java_method(
            env,
            class,
            "requireUserPresence",
            "(Ljava/lang/String;)Z",
            &[JValue::Object(&reason)],
            jvalue_to_bool,
        )
    })
}

fn new_string<'a>(env: &mut JNIEnv<'a>, text: &str) -> Result<jni::objects::JString<'a>, JniError> {
    env.new_string(text)
        .map_err(|e| JniError::JniCall(e.to_string()))
}
