//! The wakes on Android (`androidlib/`,
//! `ch.smithery.amboss.backgroundwake.BackgroundWake`): an inexact alarm
//! per name, and the entry its receiver reports a wake through
//! (`BackgroundWakeJni.nativeReportWoke`).

use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jvalue_to_unit, with_class,
};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JClass, JString, JValue};

use crate::{BackgroundWakeError, BackgroundWakeEvent};

static WAKE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// Caches the Kotlin class; called from `AmbossJni.nativeInit`.
pub fn init(env: &mut JNIEnv) {
    cache_class(
        env,
        &WAKE_CLASS,
        "ch/smithery/amboss/backgroundwake/BackgroundWake",
    );
}

/// `BackgroundWakeJni.nativeReportWoke(name)`: the wake `name` came, the
/// device is held awake for the app.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_backgroundwake_BackgroundWakeJni_nativeReportWoke(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    name: JString<'_>,
) {
    match env.get_string(&name) {
        Ok(name) => crate::platform_events::report(BackgroundWakeEvent::Woke { name: name.into() }),
        Err(error) => log::warn!("BackgroundWake: a wake's name was not read: {error}"),
    }
}

fn new_jstring<'a>(env: &mut JNIEnv<'a>, value: &str) -> Result<JString<'a>, JniError> {
    env.new_string(value)
        .map_err(|error| JniError::JniCall(error.to_string()))
}

fn failed(error: JniError) -> BackgroundWakeError {
    BackgroundWakeError::Failed(error.to_string())
}

pub(crate) fn wake_at(name: &str, at_ms: i64) -> Result<(), BackgroundWakeError> {
    with_class(&WAKE_CLASS, |env, class| {
        let name = new_jstring(env, name)?;
        call_static_java_method(
            env,
            class,
            "wakeAt",
            "(Ljava/lang/String;J)V",
            &[JValue::Object(&name), JValue::Long(at_ms)],
            jvalue_to_unit,
        )
    })
    .map_err(failed)
}

pub(crate) fn cancel_wake(name: &str) -> Result<(), BackgroundWakeError> {
    with_class(&WAKE_CLASS, |env, class| {
        let name = new_jstring(env, name)?;
        call_static_java_method(
            env,
            class,
            "cancel",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&name)],
            jvalue_to_unit,
        )
    })
    .map_err(failed)
}
