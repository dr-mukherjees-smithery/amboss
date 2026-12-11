//! ML Kit Digital Ink on Android
//! (`ch.smithery.amboss.textrecognition.TextRecognition`).

use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jvalue_to_string, with_class,
};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JValue};

static TEXT_RECOGNITION_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// Caches the Kotlin class; called from `AmbossJni.nativeInit`'s thread.
pub fn init(env: &mut JNIEnv) {
    cache_class(
        env,
        &TEXT_RECOGNITION_CLASS,
        "ch/smithery/amboss/textrecognition/TextRecognition",
    );
}

/// The lines Digital Ink reads in the strokes, as JSON. Blocks until ML Kit
/// answered.
pub fn recognize(strokes_json: &str, languages_json: &str) -> Result<String, JniError> {
    with_class(&TEXT_RECOGNITION_CLASS, |env, class| {
        let strokes = env
            .new_string(strokes_json)
            .map_err(|error| JniError::JniCall(error.to_string()))?;
        let languages = env
            .new_string(languages_json)
            .map_err(|error| JniError::JniCall(error.to_string()))?;
        call_static_java_method(
            env,
            class,
            "recognize",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
            &[JValue::Object(&strokes), JValue::Object(&languages)],
            jvalue_to_string,
        )
    })
}
