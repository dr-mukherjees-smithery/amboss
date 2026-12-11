//! The hotspot on Android (`ch.smithery.amboss.hotspot.Hotspot`): hosts a
//! `LocalOnlyHotspot` with its TCP transfer server, and joins one. The
//! system stopping the hosted hotspot arrives through
//! `HotspotJni.nativeReportStopped`.

use jni::JNIEnv;
use jni::objects::{GlobalRef, JClass, JString, JValue};
use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jbytearray_from_slice, jvalue_to_bool,
    jvalue_to_unit, jvalue_to_vec_u8, with_class,
};

use crate::{HotspotError, HotspotEvent};

static HOTSPOT_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// `Hotspot.kt`'s typed failure (`AmbossFailure`): nothing arrived within a
/// receive's wait.
const TIMED_OUT: i32 = 1;

/// Caches the Kotlin class; called from `AmbossJni.nativeInit`.
pub fn init(env: &mut JNIEnv) {
    cache_class(env, &HOTSPOT_CLASS, "ch/smithery/amboss/hotspot/Hotspot");
}

/// `HotspotJni.nativeReportStopped()`: the system stopped the hotspot this
/// phone hosted.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_hotspot_HotspotJni_nativeReportStopped(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    crate::platform_events::report(HotspotEvent::Stopped);
}

fn new_jstring<'a>(env: &mut JNIEnv<'a>, value: &str) -> Result<JString<'a>, JniError> {
    env.new_string(value)
        .map_err(|e| JniError::JniCall(e.to_string()))
}

/// A Java `long` for a wait in milliseconds; a longer one waits the longest.
fn millis(timeout_ms: u64) -> i64 {
    i64::try_from(timeout_ms).unwrap_or(i64::MAX)
}

pub fn can_host() -> Result<bool, HotspotError> {
    with_class(&HOTSPOT_CLASS, |env, class| {
        call_static_java_method(env, class, "canHost", "()Z", &[], jvalue_to_bool)
    })
    .map_err(map_hotspot_error)
}

pub fn start_hosting() -> Result<Vec<u8>, HotspotError> {
    with_class(&HOTSPOT_CLASS, |env, class| {
        call_static_java_method(env, class, "startHosting", "()[B", &[], jvalue_to_vec_u8)
    })
    .map_err(map_hotspot_error)
}

pub fn stop_hosting() -> Result<(), HotspotError> {
    // Traced either way (device round 53: a hotspot that should have
    // stopped stood for minutes, and nothing said whether the stop was
    // asked for).
    let stopped = with_class(&HOTSPOT_CLASS, |env, class| {
        call_static_java_method(env, class, "stopHosting", "()V", &[], jvalue_to_unit)
    });
    match &stopped {
        Ok(()) => log::info!("Hotspot: host stop asked"),
        Err(error) => log::warn!("Hotspot: host stop call failed: {error:?}"),
    }
    stopped.map_err(map_hotspot_error)
}

/// Whether a join asks the user first (Android 10+: the system's
/// network-request panel).
pub fn join_prompts() -> Result<bool, HotspotError> {
    with_class(&HOTSPOT_CLASS, |env, class| {
        call_static_java_method(env, class, "joinPrompts", "()Z", &[], jvalue_to_bool)
    })
    .map_err(map_hotspot_error)
}

pub fn join(ssid: &str, passphrase: &str, host_ip: &str, port: u16) -> Result<(), HotspotError> {
    with_class(&HOTSPOT_CLASS, |env, class| {
        let j_ssid = new_jstring(env, ssid)?;
        let j_passphrase = new_jstring(env, passphrase)?;
        let j_host_ip = new_jstring(env, host_ip)?;
        call_static_java_method(
            env,
            class,
            "join",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;I)V",
            &[
                JValue::Object(&j_ssid),
                JValue::Object(&j_passphrase),
                JValue::Object(&j_host_ip),
                JValue::Int(i32::from(port)),
            ],
            jvalue_to_unit,
        )
    })
    .map_err(map_hotspot_error)
}

pub fn leave(ssid: &str) -> Result<(), HotspotError> {
    with_class(&HOTSPOT_CLASS, |env, class| {
        let j_ssid = new_jstring(env, ssid)?;
        call_static_java_method(
            env,
            class,
            "leave",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&j_ssid)],
            jvalue_to_unit,
        )
    })
    .map_err(map_hotspot_error)
}

/// Withdraws a running join's network request: its panel closes and the
/// join returns at once.
pub fn abort_join() -> Result<(), HotspotError> {
    with_class(&HOTSPOT_CLASS, |env, class| {
        call_static_java_method(env, class, "abortJoin", "()V", &[], jvalue_to_unit)
    })
    .map_err(map_hotspot_error)
}

pub fn host_send_file(
    sender_id: &str,
    recipient_id: &str,
    file_name: &str,
    data: &[u8],
) -> Result<(), HotspotError> {
    with_class(&HOTSPOT_CLASS, |env, class| {
        let j_sender = new_jstring(env, sender_id)?;
        let j_recipient = new_jstring(env, recipient_id)?;
        let j_name = new_jstring(env, file_name)?;
        let j_payload = jbytearray_from_slice(env, data)?;
        call_static_java_method(
            env,
            class,
            "hostSendFile",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;[B)V",
            &[
                JValue::Object(&j_sender),
                JValue::Object(&j_recipient),
                JValue::Object(&j_name),
                JValue::Object(&j_payload),
            ],
            jvalue_to_unit,
        )
    })
    .map_err(map_hotspot_error)
}

pub fn host_receive_file(
    recipient_id: &str,
    sender_id: &str,
    timeout_ms: u64,
) -> Result<Vec<u8>, HotspotError> {
    with_class(&HOTSPOT_CLASS, |env, class| {
        let j_recipient = new_jstring(env, recipient_id)?;
        let j_sender = new_jstring(env, sender_id)?;
        call_static_java_method(
            env,
            class,
            "hostReceiveFile",
            "(Ljava/lang/String;Ljava/lang/String;J)[B",
            &[
                JValue::Object(&j_recipient),
                JValue::Object(&j_sender),
                JValue::Long(millis(timeout_ms)),
            ],
            jvalue_to_vec_u8,
        )
    })
    .map_err(map_hotspot_error)
}

pub fn client_send_file(
    host_ip: &str,
    port: u16,
    sender_id: &str,
    recipient_id: &str,
    file_name: &str,
    data: &[u8],
) -> Result<(), HotspotError> {
    with_class(&HOTSPOT_CLASS, |env, class| {
        let j_host_ip = new_jstring(env, host_ip)?;
        let j_sender = new_jstring(env, sender_id)?;
        let j_recipient = new_jstring(env, recipient_id)?;
        let j_name = new_jstring(env, file_name)?;
        let j_payload = jbytearray_from_slice(env, data)?;
        call_static_java_method(
            env,
            class,
            "clientSendFile",
            "(Ljava/lang/String;ILjava/lang/String;Ljava/lang/String;Ljava/lang/String;[B)V",
            &[
                JValue::Object(&j_host_ip),
                JValue::Int(i32::from(port)),
                JValue::Object(&j_sender),
                JValue::Object(&j_recipient),
                JValue::Object(&j_name),
                JValue::Object(&j_payload),
            ],
            jvalue_to_unit,
        )
    })
    .map_err(map_hotspot_error)
}

pub fn client_receive_file(
    host_ip: &str,
    port: u16,
    recipient_id: &str,
    sender_id: &str,
    timeout_ms: u64,
) -> Result<Vec<u8>, HotspotError> {
    with_class(&HOTSPOT_CLASS, |env, class| {
        let j_host_ip = new_jstring(env, host_ip)?;
        let j_recipient = new_jstring(env, recipient_id)?;
        let j_sender = new_jstring(env, sender_id)?;
        call_static_java_method(
            env,
            class,
            "clientReceiveFile",
            "(Ljava/lang/String;ILjava/lang/String;Ljava/lang/String;J)[B",
            &[
                JValue::Object(&j_host_ip),
                JValue::Int(i32::from(port)),
                JValue::Object(&j_recipient),
                JValue::Object(&j_sender),
                JValue::Long(millis(timeout_ms)),
            ],
            jvalue_to_vec_u8,
        )
    })
    .map_err(map_hotspot_error)
}

fn map_hotspot_error(error: JniError) -> HotspotError {
    match error {
        // A receive wait that ran out is quiet; everything else broke.
        JniError::Failure {
            code: TIMED_OUT, ..
        } => HotspotError::Timeout,
        // A socket that timed out (`SocketTimeoutException`): quiet as well.
        JniError::JavaException { class, .. } if class.ends_with("TimeoutException") => {
            HotspotError::Timeout
        }
        JniError::JavaException { class, msg } => HotspotError::ApiCall(format!("{class}: {msg}")),
        other => HotspotError::ApiCall(other.to_string()),
    }
}
