//! What only the SDK tells about the device (`ch.smithery.amboss.deviceinfo.DeviceInfo`).

use jni::JNIEnv;
use jni::objects::GlobalRef;
use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jvalue_to_string, with_class,
};

static DEVICE_INFO_CLASS: OnceLock<GlobalRef> = OnceLock::new();

pub fn init(env: &mut JNIEnv) {
    cache_class(
        env,
        &DEVICE_INFO_CLASS,
        "ch/smithery/amboss/deviceinfo/DeviceInfo",
    );
}

fn call_string(method: &str) -> Result<String, JniError> {
    with_class(&DEVICE_INFO_CLASS, |env, class| {
        call_static_java_method(
            env,
            class,
            method,
            "()Ljava/lang/String;",
            &[],
            jvalue_to_string,
        )
    })
}

/// The name the user gave the device (API 25+), else the model.
pub fn name() -> Result<String, JniError> {
    call_string("name")
}

/// The app's version name and build number, `name (code)`.
pub fn app_version() -> Result<String, JniError> {
    call_string("appVersion")
}
