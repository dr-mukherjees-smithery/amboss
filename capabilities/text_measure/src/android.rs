//! `StaticLayout` on Android (`ch.smithery.amboss.textmeasure.TextMeasure`).

use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jvalue_to_string, with_class,
};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JValue};

use crate::TextMeasureError;

static TEXT_MEASURE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// The typed failure `TextMeasure.kt` throws (`AmbossFailure`): the font's
/// name as its message.
const UNKNOWN_FONT: i32 = 0;

/// Caches the Kotlin class; called from `AmbossJni.nativeInit`'s thread.
pub fn init(env: &mut JNIEnv) {
    cache_class(
        env,
        &TEXT_MEASURE_CLASS,
        "ch/smithery/amboss/textmeasure/TextMeasure",
    );
}

/// The line ends `StaticLayout` lays the request out with, as JSON.
pub fn line_ends(request_json: &str) -> Result<Vec<u8>, TextMeasureError> {
    with_class(&TEXT_MEASURE_CLASS, |env, class| {
        let request = env
            .new_string(request_json)
            .map_err(|error| JniError::JniCall(error.to_string()))?;
        call_static_java_method(
            env,
            class,
            "lineEnds",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[JValue::Object(&request)],
            jvalue_to_string,
        )
    })
    .map(String::into_bytes)
    .map_err(|error| match error {
        JniError::Failure {
            code: UNKNOWN_FONT,
            msg,
        } => TextMeasureError::UnknownFont(msg),
        other => TextMeasureError::Unavailable(other.to_string()),
    })
}
