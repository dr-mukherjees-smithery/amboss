//! The JNI glue every Android capability needs: the process's `JavaVM`,
//! attaching a thread, a cached class, a static call, the error they share.
//!
//! One convention for every Kotlin entry: it returns its value (`null` means
//! absent) and fails only by throwing. A capability's typed failure throws
//! `ch.smithery.amboss.AmbossFailure(code, message)`, which
//! [`call_static_java_method`] maps to [`JniError::Failure`]; any other
//! exception becomes [`JniError::JavaException`].

use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue, JValueGen};
use jni::{AttachGuard, JNIEnv, JavaVM};
use std::error::Error as StdError;
use std::fmt;
use std::sync::OnceLock;

static JVM: OnceLock<JavaVM> = OnceLock::new();

/// Stores the process's `JavaVM`; the first call wins (`nativeInit` runs once
/// per process, a second activity finds it set).
pub fn set_jvm(jvm: JavaVM) {
    let _ = JVM.set(jvm);
}

/// The Kotlin class of a capability's typed failure.
const AMBOSS_FAILURE: &str = "ch.smithery.amboss.AmbossFailure";

/// The process's `JavaVM`; [`JniError::NoJvm`] before
/// `AmbossJni.nativeInit()` ran — a wiring fault of the app.
pub fn jvm() -> Result<&'static JavaVM, JniError> {
    JVM.get().ok_or(JniError::NoJvm)
}

/// The calling thread, attached to the JVM.
pub fn attach_env() -> Result<AttachGuard<'static>, JniError> {
    jvm()?
        .attach_current_thread()
        .map_err(JniError::AttachThread)
}

/// Caches `name` (`com/example/Foo`) in `cache`. Call it from a module's
/// `init`, on the thread `nativeInit` runs on.
pub fn cache_class(env: &mut JNIEnv, cache: &OnceLock<GlobalRef>, name: &str) {
    let Ok(class) = env.find_class(name) else {
        env.exception_clear().ok();
        return;
    };
    if let Ok(global) = env.new_global_ref(class) {
        let _ = cache.set(global);
    }
}

/// Runs `f` on an attached thread with the class `class_cache` holds.
pub fn with_class<F, R>(class_cache: &'static OnceLock<GlobalRef>, f: F) -> Result<R, JniError>
where
    F: for<'a> FnOnce(&mut JNIEnv<'a>, JClass<'a>) -> Result<R, JniError>,
{
    let mut guard = attach_env()?;
    let env = &mut *guard;
    let class_global = class_cache
        .get()
        .ok_or_else(|| JniError::JniCall("class not cached; did its init run?".to_string()))?;
    let class_local = env
        .new_local_ref(class_global.as_obj())
        .map_err(|e| JniError::JniCall(e.to_string()))?;
    f(env, JClass::from(class_local))
}

/// Calls a static method and hands its result to `process_result`; an
/// `AmbossFailure` becomes [`JniError::Failure`], any other Java exception
/// [`JniError::JavaException`].
pub fn call_static_java_method<'a, R, G>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    method_name: &str,
    method_sig: &str,
    args: &[JValue<'_, '_>],
    process_result: G,
) -> Result<R, JniError>
where
    G: FnOnce(&mut JNIEnv<'a>, JValueGen<JObject<'a>>) -> Result<R, JniError>,
{
    let out = env
        .call_static_method(class, method_name, method_sig, args)
        .map_err(|e| match e {
            jni::errors::Error::JavaException => process_java_exception(env),
            other => JniError::JniCall(other.to_string()),
        })?;
    process_result(env, out)
}

/// A Java `String` result as Rust text.
pub fn jvalue_to_string(
    env: &mut JNIEnv<'_>,
    value: JValueGen<JObject<'_>>,
) -> Result<String, JniError> {
    let object = value.l().map_err(|e| JniError::JniCall(e.to_string()))?;
    let string = JString::from(object);
    let text = env
        .get_string(&string)
        .map_err(|e| JniError::JniCall(e.to_string()))?;
    Ok(text.into())
}

/// A Java `byte[]` result as bytes.
pub fn jvalue_to_vec_u8(
    env: &mut JNIEnv<'_>,
    value: JValueGen<JObject<'_>>,
) -> Result<Vec<u8>, JniError> {
    let arr_obj = value
        .l()
        .map_err(|jerr| JniError::JniCall(jerr.to_string()))?;
    let arr = JByteArray::from(arr_obj);
    env.convert_byte_array(&arr)
        .map_err(|jerr| JniError::JniCall(jerr.to_string()))
}

/// A Java `byte[]` result that may be `null`.
pub fn jvalue_to_opt_vec_u8(
    env: &mut JNIEnv<'_>,
    value: JValueGen<JObject<'_>>,
) -> Result<Option<Vec<u8>>, JniError> {
    let object = value.l().map_err(|e| JniError::JniCall(e.to_string()))?;
    if object.is_null() {
        return Ok(None);
    }
    env.convert_byte_array(JByteArray::from(object))
        .map(Some)
        .map_err(|e| JniError::JniCall(e.to_string()))
}

/// A Java `boolean` result.
pub fn jvalue_to_bool(_: &mut JNIEnv<'_>, value: JValueGen<JObject<'_>>) -> Result<bool, JniError> {
    value.z().map_err(|e| JniError::JniCall(e.to_string()))
}

/// A Java `void` result.
pub fn jvalue_to_unit(_: &mut JNIEnv<'_>, _: JValueGen<JObject<'_>>) -> Result<(), JniError> {
    Ok(())
}

/// Bytes as a new Java `byte[]`.
pub fn jbytearray_from_slice<'a>(
    env: &mut JNIEnv<'a>,
    bytes: &[u8],
) -> Result<JByteArray<'a>, JniError> {
    let arr = env
        .new_byte_array(bytes.len() as i32)
        .map_err(|e| JniError::JniCall(e.to_string()))?;
    env.set_byte_array_region(
        &arr,
        0,
        &(bytes.iter().map(|&b| b as i8).collect::<Vec<i8>>()),
    )
    .map_err(|e| JniError::JniCall(e.to_string()))?;
    Ok(arr)
}

/// What a thrown exception means: a typed failure when it is an
/// `AmbossFailure` with its code, any other exception as it is.
pub fn exception_error(class: String, msg: String, code: Option<i32>) -> JniError {
    match code {
        Some(code) if class == AMBOSS_FAILURE => JniError::Failure { code, msg },
        _ => JniError::JavaException { class, msg },
    }
}

fn process_java_exception(env: &mut JNIEnv<'_>) -> JniError {
    let mut class_name = "<unknown>".to_string();
    let mut msg = String::new();
    let mut code = None;

    if let Ok(ex) = env.exception_occurred() {
        let _ = env.exception_clear();

        if let Ok(ex_cls) = env.get_object_class(&ex)
            && let Ok(name_obj) = env
                .call_method(ex_cls, "getName", "()Ljava/lang/String;", &[])
                .and_then(|v| v.l())
            && let Ok(name_jstr) = env.get_string(&JString::from(name_obj))
        {
            class_name = name_jstr.into();
        }

        if let Ok(msg_obj) = env
            .call_method(&ex, "getMessage", "()Ljava/lang/String;", &[])
            .and_then(|v| v.l())
            && let Ok(msg_jstr) = env.get_string(&JString::from(msg_obj))
        {
            msg = msg_jstr.into();
        }

        if class_name == AMBOSS_FAILURE {
            code = env.get_field(&ex, "code", "I").and_then(|v| v.i()).ok();
        }
    }

    exception_error(class_name, msg, code)
}

#[derive(Debug)]
pub enum JniError {
    /// `AmbossJni.nativeInit()` did not run: there is no JVM.
    NoJvm,
    AttachThread(jni::errors::Error),
    JniCall(String),
    /// A capability's typed failure: `AmbossFailure(code, msg)`.
    Failure {
        code: i32,
        msg: String,
    },
    JavaException {
        class: String,
        msg: String,
    },
}

impl fmt::Display for JniError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            JniError::NoJvm => write!(f, "No JVM; did AmbossJni.nativeInit() run?"),
            JniError::AttachThread(e) => write!(f, "Failed to attach current thread to JVM: {}", e),
            JniError::JniCall(s) => write!(f, "JNI call failed: {}", s),
            JniError::Failure { code, msg } => write!(f, "{msg} (failure {code})"),
            JniError::JavaException { class, msg } => {
                write!(f, "Java exception occurred: {}: {}", class, msg)
            }
        }
    }
}

impl StdError for JniError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            JniError::AttachThread(e) => Some(e),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: Kotlin throws a capability's typed failure: it reaches Rust
    // with its code and message; any other exception, or an AmbossFailure
    // whose code could not be read, stays a Java exception.
    #[test]
    fn an_amboss_failure_is_a_typed_failure() {
        assert!(matches!(
            exception_error(AMBOSS_FAILURE.to_string(), "powered off".to_string(), Some(3)),
            JniError::Failure { code: 3, msg } if msg == "powered off"
        ));
        assert!(matches!(
            exception_error(
                "java.lang.IllegalStateException".to_string(),
                "no lock".to_string(),
                Some(3)
            ),
            JniError::JavaException { class, msg }
                if class == "java.lang.IllegalStateException" && msg == "no lock"
        ));
        assert!(matches!(
            exception_error(AMBOSS_FAILURE.to_string(), "unread".to_string(), None),
            JniError::JavaException { .. }
        ));
    }
}
