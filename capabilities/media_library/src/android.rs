//! MediaStore on Android (`ch.smithery.amboss.medialibrary.MediaLibrary`):
//! every call answers bytes in the wire `media_library.rs` decodes; the
//! failures the domain acts on arrive typed ([`crate::failure`]). The calls
//! that read or write the capability's preferences take their name
//! ([`crate::stored_names::preferences`]).

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jbytearray_from_slice, jvalue_to_bool,
    jvalue_to_unit, jvalue_to_vec_u8, with_class,
};
use jni::JNIEnv;
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue, JValueGen};
use std::sync::OnceLock;

use crate::MediaLibraryError;
use crate::failure::typed_failure;
use crate::media_library::SavedAnswer;

static MEDIA_LIBRARY_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// Caches the Kotlin class; called from `AmbossJni.nativeInit`'s thread.
pub fn init(env: &mut JNIEnv) {
    cache_class(
        env,
        &MEDIA_LIBRARY_CLASS,
        "ch/smithery/amboss/medialibrary/MediaLibrary",
    );
}

fn with_media_library_class<F, R>(f: F) -> Result<R, JniError>
where
    F: for<'a> FnOnce(&mut JNIEnv<'a>, JClass<'a>) -> Result<R, JniError>,
{
    with_class(&MEDIA_LIBRARY_CLASS, f)
}

fn call_list_media_since<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    preferences: &str,
    since_epoch_ms: i64,
) -> Result<Vec<u8>, JniError> {
    let j_preferences = new_string(env, preferences)?;
    call_static_java_method(
        env,
        class,
        "listMediaSince",
        "(Ljava/lang/String;J)[B",
        &[JValue::Object(&j_preferences), JValue::Long(since_epoch_ms)],
        jvalue_to_vec_u8,
    )
}

fn call_list_media_changes_since<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    preferences: &str,
    since_epoch_ms: i64,
    known: &[u8],
) -> Result<Vec<u8>, JniError> {
    let j_preferences = new_string(env, preferences)?;
    let j_known = jbytearray_from_slice(env, known)?;
    call_static_java_method(
        env,
        class,
        "listMediaChangesSince",
        "(Ljava/lang/String;J[B)[B",
        &[
            JValue::Object(&j_preferences),
            JValue::Long(since_epoch_ms),
            JValue::Object(&j_known),
        ],
        jvalue_to_vec_u8,
    )
}

fn call_permission_status<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    preferences: &str,
) -> Result<i32, JniError> {
    let j_preferences = new_string(env, preferences)?;
    call_static_java_method(
        env,
        class,
        "permissionStatus",
        "(Ljava/lang/String;)I",
        &[JValue::Object(&j_preferences)],
        jvalue_to_i32,
    )
}

fn call_request_permission<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    preferences: &str,
) -> Result<i32, JniError> {
    let j_preferences = new_string(env, preferences)?;
    call_static_java_method(
        env,
        class,
        "requestPermission",
        "(Ljava/lang/String;)I",
        &[JValue::Object(&j_preferences)],
        jvalue_to_i32,
    )
}

fn call_request_additional_access<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    preferences: &str,
) -> Result<(), JniError> {
    let j_preferences = new_string(env, preferences)?;
    call_static_java_method(
        env,
        class,
        "requestAdditionalAccess",
        "(Ljava/lang/String;)V",
        &[JValue::Object(&j_preferences)],
        jvalue_to_unit,
    )
}

fn call_open_settings<'a>(env: &mut JNIEnv<'a>, class: JClass<'a>) -> Result<(), JniError> {
    call_static_java_method(env, class, "openSettings", "()V", &[], jvalue_to_unit)
}

fn call_has_os_trash<'a>(env: &mut JNIEnv<'a>, class: JClass<'a>) -> Result<bool, JniError> {
    call_static_java_method(env, class, "hasOsTrash", "()Z", &[], jvalue_to_bool)
}

fn call_supports_in_app_trash_restore<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
) -> Result<bool, JniError> {
    call_static_java_method(
        env,
        class,
        "supportsInAppTrashRestore",
        "()Z",
        &[],
        jvalue_to_bool,
    )
}

fn call_get_media_data<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    id: &str,
) -> Result<Vec<u8>, JniError> {
    let j_id = new_string(env, id)?;
    call_static_java_method(
        env,
        class,
        "getMediaData",
        "(Ljava/lang/String;)[B",
        &[JValue::Object(&j_id)],
        jvalue_to_vec_u8,
    )
}

fn call_get_playable_uri<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    id: &str,
) -> Result<Vec<u8>, JniError> {
    let j_id = new_string(env, id)?;
    call_static_java_method(
        env,
        class,
        "getPlayableUri",
        "(Ljava/lang/String;)[B",
        &[JValue::Object(&j_id)],
        jvalue_to_vec_u8,
    )
}

fn call_get_media_thumbnail<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    id: &str,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, JniError> {
    let j_id = new_string(env, id)?;
    call_static_java_method(
        env,
        class,
        "getMediaThumbnail",
        "(Ljava/lang/String;II)[B",
        &[
            JValue::Object(&j_id),
            JValue::Int(width as i32),
            JValue::Int(height as i32),
        ],
        jvalue_to_vec_u8,
    )
}

fn call_delete_media<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    preferences: &str,
    payload: &[u8],
) -> Result<Vec<u8>, JniError> {
    let j_preferences = new_string(env, preferences)?;
    let j_payload = jbytearray_from_slice(env, payload)?;
    call_static_java_method(
        env,
        class,
        "deleteMedia",
        "(Ljava/lang/String;[B)[B",
        &[JValue::Object(&j_preferences), JValue::Object(&j_payload)],
        jvalue_to_vec_u8,
    )
}

fn call_restore_media<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    payload: &[u8],
) -> Result<Vec<u8>, JniError> {
    let j_payload = jbytearray_from_slice(env, payload)?;
    call_static_java_method(
        env,
        class,
        "restoreMedia",
        "([B)[B",
        &[JValue::Object(&j_payload)],
        jvalue_to_vec_u8,
    )
}

fn call_save_media<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    preferences: &str,
    file_name: &str,
    data: &[u8],
    album: Option<&str>,
) -> Result<SavedAnswer, JniError> {
    let j_preferences = new_string(env, preferences)?;
    let j_name = new_string(env, file_name)?;
    let j_payload = jbytearray_from_slice(env, data)?;
    let album_obj = optional_string(env, album)?;
    call_static_java_method(
        env,
        class,
        "saveMedia",
        "(Ljava/lang/String;Ljava/lang/String;[BLjava/lang/String;)[B",
        &[
            JValue::Object(&j_preferences),
            JValue::Object(&j_name),
            JValue::Object(&j_payload),
            JValue::Object(&album_obj),
        ],
        jvalue_to_saved,
    )
}

fn call_decode_capabilities<'a>(env: &mut JNIEnv<'a>, class: JClass<'a>) -> Result<i32, JniError> {
    call_static_java_method(env, class, "decodeCapabilities", "()I", &[], jvalue_to_i32)
}

fn call_get_media_rendition<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    id: &str,
    receiver: u8,
) -> Result<Vec<u8>, JniError> {
    let j_id = new_string(env, id)?;
    call_static_java_method(
        env,
        class,
        "getMediaRendition",
        "(Ljava/lang/String;I)[B",
        &[JValue::Object(&j_id), JValue::Int(i32::from(receiver))],
        jvalue_to_vec_u8,
    )
}

fn call_save_media_rendition<'a>(
    env: &mut JNIEnv<'a>,
    class: JClass<'a>,
    preferences: &str,
    file_name: &str,
    payload: &[u8],
    album: Option<&str>,
) -> Result<SavedAnswer, JniError> {
    let j_preferences = new_string(env, preferences)?;
    let j_name = new_string(env, file_name)?;
    let j_payload = jbytearray_from_slice(env, payload)?;
    let album_obj = optional_string(env, album)?;
    call_static_java_method(
        env,
        class,
        "saveMediaRendition",
        "(Ljava/lang/String;Ljava/lang/String;[BLjava/lang/String;)[B",
        &[
            JValue::Object(&j_preferences),
            JValue::Object(&j_name),
            JValue::Object(&j_payload),
            JValue::Object(&album_obj),
        ],
        jvalue_to_saved,
    )
}

pub fn decode_capabilities() -> Result<u8, MediaLibraryError> {
    let flags = with_media_library_class(call_decode_capabilities).map_err(map_media_error)?;
    u8::try_from(flags).map_err(|_| {
        MediaLibraryError::DecodeFailed(format!("Unexpected decode capability flags: {flags}"))
    })
}

pub fn get_media_rendition(id: &str, receiver: u8) -> Result<Vec<u8>, MediaLibraryError> {
    with_media_library_class(|env, class| call_get_media_rendition(env, class, id, receiver))
        .map_err(map_media_error)
}

pub fn save_media_rendition(
    preferences: &str,
    file_name: &str,
    payload: &[u8],
    album: Option<&str>,
) -> Result<SavedAnswer, MediaLibraryError> {
    with_media_library_class(|env, class| {
        call_save_media_rendition(env, class, preferences, file_name, payload, album)
    })
    .map_err(map_media_error)
}

pub fn list_media_since(
    preferences: &str,
    since_epoch_ms: i64,
) -> Result<Vec<u8>, MediaLibraryError> {
    with_media_library_class(|env, class| {
        call_list_media_since(env, class, preferences, since_epoch_ms)
    })
    .map_err(map_media_error)
}

pub fn list_media_changes_since(
    preferences: &str,
    since_epoch_ms: i64,
    known: &[u8],
) -> Result<Vec<u8>, MediaLibraryError> {
    with_media_library_class(|env, class| {
        call_list_media_changes_since(env, class, preferences, since_epoch_ms, known)
    })
    .map_err(map_media_error)
}

pub fn permission_status(preferences: &str) -> Result<u8, MediaLibraryError> {
    let value =
        with_media_library_class(|env, class| call_permission_status(env, class, preferences))
            .map_err(map_media_error)?;
    to_permission_code(value)
}

pub fn has_os_trash() -> Result<bool, MediaLibraryError> {
    with_media_library_class(call_has_os_trash).map_err(map_media_error)
}

pub fn supports_in_app_trash_restore() -> Result<bool, MediaLibraryError> {
    with_media_library_class(call_supports_in_app_trash_restore).map_err(map_media_error)
}

pub fn request_permission(preferences: &str) -> Result<u8, MediaLibraryError> {
    let value =
        with_media_library_class(|env, class| call_request_permission(env, class, preferences))
            .map_err(map_media_error)?;
    to_permission_code(value)
}

pub fn request_additional_access(preferences: &str) -> Result<(), MediaLibraryError> {
    with_media_library_class(|env, class| call_request_additional_access(env, class, preferences))
        .map_err(map_media_error)
}

pub fn open_settings() -> Result<(), MediaLibraryError> {
    with_media_library_class(call_open_settings).map_err(map_media_error)
}

pub fn get_media_data(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
    with_media_library_class(|env, class| call_get_media_data(env, class, id))
        .map_err(map_media_error)
}

pub fn get_playable_uri(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
    with_media_library_class(|env, class| call_get_playable_uri(env, class, id))
        .map_err(map_media_error)
}

pub fn get_media_thumbnail(
    id: &str,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, MediaLibraryError> {
    with_media_library_class(|env, class| call_get_media_thumbnail(env, class, id, width, height))
        .map_err(map_media_error)
}

pub fn delete_media(preferences: &str, payload: &[u8]) -> Result<Vec<u8>, MediaLibraryError> {
    with_media_library_class(|env, class| call_delete_media(env, class, preferences, payload))
        .map_err(map_media_error)
}

pub fn restore_media(payload: &[u8]) -> Result<Vec<u8>, MediaLibraryError> {
    with_media_library_class(|env, class| call_restore_media(env, class, payload))
        .map_err(map_media_error)
}

pub fn save_media(
    preferences: &str,
    file_name: &str,
    data: &[u8],
    album: Option<&str>,
) -> Result<SavedAnswer, MediaLibraryError> {
    with_media_library_class(|env, class| {
        call_save_media(env, class, preferences, file_name, data, album)
    })
    .map_err(map_media_error)
}

fn to_permission_code(value: i32) -> Result<u8, MediaLibraryError> {
    u8::try_from(value)
        .ok()
        .filter(|code| *code <= 4)
        .ok_or_else(|| {
            MediaLibraryError::DecodeFailed(format!("Unexpected permission state code: {value}"))
        })
}

/// A typed failure as what it means; any other exception as an API error
/// naming its class.
fn map_media_error(error: JniError) -> MediaLibraryError {
    match error {
        JniError::Failure { code, msg } => u32::try_from(code)
            .ok()
            .and_then(|code| typed_failure(code, &msg))
            .unwrap_or_else(|| MediaLibraryError::ApiCall(format!("failure {code}: {msg}"))),
        JniError::JavaException { class, msg } => {
            MediaLibraryError::ApiCall(format!("{class}: {msg}"))
        }
        other => MediaLibraryError::ApiCall(other.to_string()),
    }
}

/// A Java `int` result; `amboss_ffi_android` has none.
fn jvalue_to_i32(_: &mut JNIEnv<'_>, value: JValueGen<JObject<'_>>) -> Result<i32, JniError> {
    value.i().map_err(|e| JniError::JniCall(e.to_string()))
}

/// A save's answer: Kotlin throws only where nothing was saved, so a call
/// that returned saved – its bytes unreadable is no failure of the call.
fn jvalue_to_saved(
    env: &mut JNIEnv<'_>,
    value: JValueGen<JObject<'_>>,
) -> Result<SavedAnswer, JniError> {
    Ok(jvalue_to_vec_u8(env, value).map_err(|error| error.to_string()))
}

fn new_string<'a>(env: &mut JNIEnv<'a>, text: &str) -> Result<JString<'a>, JniError> {
    env.new_string(text)
        .map_err(|e| JniError::JniCall(e.to_string()))
}

/// `text` as a Java `String`, or `null` without one.
fn optional_string<'a>(env: &mut JNIEnv<'a>, text: Option<&str>) -> Result<JObject<'a>, JniError> {
    text.map_or(Ok(JObject::null()), |value| {
        new_string(env, value).map(JObject::from)
    })
}
