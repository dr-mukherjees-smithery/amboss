//! The Android Wi-Fi Aware wire
//! (`ch.smithery.amboss.wifiaware.WifiAwareTransfer`). A send and a receive
//! name the service to publish and subscribe to and the data path's
//! passphrase.

use jni::JNIEnv;
use jni::objects::{GlobalRef, JString, JValue};
use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jbytearray_from_slice, jvalue_to_bool,
    jvalue_to_unit, jvalue_to_vec_u8, with_class,
};

use crate::WifiAwareError;

static WIFI_AWARE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// The `AmbossFailure` code `WifiAwareTransfer.receiveFile` throws when its
/// wait ran out.
const RECEIVE_TIMED_OUT: i32 = 0;

/// Caches the Kotlin class; the facade's `nativeInit` calls it.
pub fn init(env: &mut JNIEnv) {
    cache_class(
        env,
        &WIFI_AWARE_CLASS,
        "ch/smithery/amboss/wifiaware/WifiAwareTransfer",
    );
}

/// Whether the hardware, the system service and API 29+ are there; never
/// a failure on the Kotlin side.
pub fn is_available() -> Result<bool, WifiAwareError> {
    with_class(&WIFI_AWARE_CLASS, |env, class| {
        call_static_java_method(env, class, "isAvailable", "()Z", &[], jvalue_to_bool)
    })
    .map_err(map_wifi_error)
}

/// Delivers one file to the phone listening as `peer_id`
/// (`WifiAwareTransfer.sendFile`); returns once it acknowledged it.
pub fn send_file(
    service: &str,
    passphrase: &str,
    own_id: &str,
    peer_id: &str,
    file_name: &str,
    data: &[u8],
) -> Result<(), WifiAwareError> {
    with_class(&WIFI_AWARE_CLASS, |env, class| {
        let (service, passphrase, own_id, peer_id, file_name) = (
            new_string(env, service)?,
            new_string(env, passphrase)?,
            new_string(env, own_id)?,
            new_string(env, peer_id)?,
            new_string(env, file_name)?,
        );
        let data = jbytearray_from_slice(env, data)?;
        call_static_java_method(
            env,
            class,
            "sendFile",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;[B)V",
            &[
                JValue::Object(&service),
                JValue::Object(&passphrase),
                JValue::Object(&own_id),
                JValue::Object(&peer_id),
                JValue::Object(&file_name),
                JValue::Object(&data),
            ],
            jvalue_to_unit,
        )
    })
    .map_err(map_wifi_error)
}

/// The oldest file that arrived for `own_id`, framed `[sender][fileName]
/// [data]` (`WifiAwareTransfer.receiveFile`).
pub fn receive_file(
    service: &str,
    passphrase: &str,
    own_id: &str,
    timeout_ms: u64,
) -> Result<Vec<u8>, WifiAwareError> {
    with_class(&WIFI_AWARE_CLASS, |env, class| {
        let (service, passphrase, own_id) = (
            new_string(env, service)?,
            new_string(env, passphrase)?,
            new_string(env, own_id)?,
        );
        call_static_java_method(
            env,
            class,
            "receiveFile",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)[B",
            &[
                JValue::Object(&service),
                JValue::Object(&passphrase),
                JValue::Object(&own_id),
                JValue::Long(i64::try_from(timeout_ms).unwrap_or(i64::MAX)),
            ],
            jvalue_to_vec_u8,
        )
    })
    .map_err(map_wifi_error)
}

fn map_wifi_error(error: JniError) -> WifiAwareError {
    match error {
        JniError::Failure {
            code: RECEIVE_TIMED_OUT,
            ..
        } => WifiAwareError::Timeout,
        // A send whose socket timed out (`SocketTimeoutException`) is a
        // timeout too; everything else broke.
        JniError::JavaException { class, .. } if class.ends_with("TimeoutException") => {
            WifiAwareError::Timeout
        }
        JniError::JavaException { class, msg } => {
            WifiAwareError::ApiCall(format!("{class}: {msg}"))
        }
        other => WifiAwareError::ApiCall(other.to_string()),
    }
}

fn new_string<'a>(env: &mut JNIEnv<'a>, text: &str) -> Result<JString<'a>, JniError> {
    env.new_string(text)
        .map_err(|e| JniError::JniCall(e.to_string()))
}
