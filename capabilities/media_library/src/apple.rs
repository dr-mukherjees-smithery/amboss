//! The Photos library on iOS (`swift/MediaLibrary.swift`): every call
//! answers bytes in the wire `media_library.rs` decodes; the failures the
//! domain acts on arrive typed ([`crate::failure`]).

use std::ffi::{CString, c_char};

use amboss_device_info::AppId;
use amboss_ffi_apple::{SwiftFailure, c_text, call, required, yes};

use crate::MediaLibraryError;
use crate::failure::typed_failure;
use crate::media_library::SavedAnswer;

unsafe extern "C" {
    fn amboss_media_library_list_since(
        cutoff_epoch_ms: i64,
        change_token_key: *const c_char,
        last_cutoff_key: *const c_char,
        last_full_fetch_key: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_list_changes_since(
        cutoff_epoch_ms: i64,
        change_token_key: *const c_char,
        last_cutoff_key: *const c_char,
        last_full_fetch_key: *const c_char,
        encoded_known: *const u8,
        known_length: usize,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_permission_status(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_request_permission(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_request_additional_access(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_open_settings(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_get_data(
        asset_id: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_download_original(
        asset_id: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_get_file_info(
        asset_id: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_get_thumbnail(
        asset_id: *const c_char,
        width: u32,
        height: u32,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_get_playable_uri(
        asset_id: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_delete(
        encoded_ids: *const u8,
        length: usize,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_save(
        file_name: *const c_char,
        data: *const u8,
        data_length: usize,
        album: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_decode_capabilities(
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_get_rendition(
        asset_id: *const c_char,
        receiver: u8,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
    fn amboss_media_library_save_rendition(
        file_name: *const c_char,
        payload: *const u8,
        payload_length: usize,
        album: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
}

/// The UserDefaults keys of the incremental listing's anchor
/// ([`crate::stored_names`]).
pub struct ListingKeys {
    change_token: CString,
    last_cutoff: CString,
    last_full_fetch: CString,
}

impl ListingKeys {
    /// The keys of `app_id`; an app id holds no NUL, so none is lost.
    pub fn new(app_id: AppId) -> Self {
        let key = |name: String| CString::new(name).unwrap_or_default();
        Self {
            change_token: key(crate::stored_names::change_token_key(app_id)),
            last_cutoff: key(crate::stored_names::last_cutoff_key(app_id)),
            last_full_fetch: key(crate::stored_names::last_full_fetch_key(app_id)),
        }
    }
}

pub fn list_media_since(
    keys: &ListingKeys,
    since_epoch_ms: i64,
) -> Result<Vec<u8>, MediaLibraryError> {
    required(call(|out, out_len, err| unsafe {
        amboss_media_library_list_since(
            since_epoch_ms,
            keys.change_token.as_ptr(),
            keys.last_cutoff.as_ptr(),
            keys.last_full_fetch.as_ptr(),
            out,
            out_len,
            err,
        )
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ReadFailed))
}

/// The listing and which of the `known` ids (encoded as a list) are gone.
pub fn list_media_changes_since(
    keys: &ListingKeys,
    since_epoch_ms: i64,
    known: &[u8],
) -> Result<Vec<u8>, MediaLibraryError> {
    required(call(|out, out_len, err| unsafe {
        amboss_media_library_list_changes_since(
            since_epoch_ms,
            keys.change_token.as_ptr(),
            keys.last_cutoff.as_ptr(),
            keys.last_full_fetch.as_ptr(),
            known.as_ptr(),
            known.len(),
            out,
            out_len,
            err,
        )
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ReadFailed))
}

pub fn permission_status() -> Result<u8, MediaLibraryError> {
    let bytes = required(call(|out, out_len, err| unsafe {
        amboss_media_library_permission_status(out, out_len, err)
    }))
    .map_err(|failure| MediaLibraryError::ApiCall(failure.to_string()))?;
    decode_permission_code(bytes.as_slice())
}

pub fn request_permission() -> Result<u8, MediaLibraryError> {
    let bytes = required(call(|out, out_len, err| unsafe {
        amboss_media_library_request_permission(out, out_len, err)
    }))
    .map_err(|failure| MediaLibraryError::ApiCall(failure.to_string()))?;
    decode_permission_code(bytes.as_slice())
}

pub fn request_additional_access() -> Result<(), MediaLibraryError> {
    let answer = required(call(|out, out_len, err| unsafe {
        amboss_media_library_request_additional_access(out, out_len, err)
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ApiCall))?;
    yes(&answer).then_some(()).ok_or_else(|| {
        MediaLibraryError::ApiCall("iOS: requestAdditionalAccess returned false".into())
    })
}

pub fn open_settings() -> Result<(), MediaLibraryError> {
    let answer = required(call(|out, out_len, err| unsafe {
        amboss_media_library_open_settings(out, out_len, err)
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ApiCall))?;
    yes(&answer)
        .then_some(())
        .ok_or_else(|| MediaLibraryError::ApiCall("iOS: openSettings returned false".into()))
}

pub fn get_media_data(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
    let id_c = to_cstring(id)?;
    required(call(|out, out_len, err| unsafe {
        amboss_media_library_get_data(id_c.as_ptr(), out, out_len, err)
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ReadFailed))
}

/// The original of `id`, fetched from iCloud when it is not on the phone.
pub fn download_original(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
    let id_c = to_cstring(id)?;
    required(call(|out, out_len, err| unsafe {
        amboss_media_library_download_original(id_c.as_ptr(), out, out_len, err)
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ReadFailed))
}

pub fn get_media_file_info(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
    let id_c = to_cstring(id)?;
    required(call(|out, out_len, err| unsafe {
        amboss_media_library_get_file_info(id_c.as_ptr(), out, out_len, err)
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ReadFailed))
}

pub fn get_media_thumbnail(
    id: &str,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, MediaLibraryError> {
    let id_c = to_cstring(id)?;
    required(call(|out, out_len, err| unsafe {
        amboss_media_library_get_thumbnail(id_c.as_ptr(), width, height, out, out_len, err)
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ThumbnailFailed))
}

pub fn get_playable_uri(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
    let id_c = to_cstring(id)?;
    required(call(|out, out_len, err| unsafe {
        amboss_media_library_get_playable_uri(id_c.as_ptr(), out, out_len, err)
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ReadFailed))
}

pub fn delete_media(payload: &[u8]) -> Result<Vec<u8>, MediaLibraryError> {
    required(call(|out, out_len, err| unsafe {
        amboss_media_library_delete(payload.as_ptr(), payload.len(), out, out_len, err)
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::DeleteFailed))
}

pub fn save_media(
    file_name: &str,
    data: &[u8],
    album: Option<&str>,
) -> Result<SavedAnswer, MediaLibraryError> {
    let name_c = to_cstring(file_name)?;
    let album_c = album.map(to_cstring).transpose()?;
    let album_ptr = album_c
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    saved(call(|out, out_len, err| unsafe {
        amboss_media_library_save(
            name_c.as_ptr(),
            data.as_ptr(),
            data.len(),
            album_ptr,
            out,
            out_len,
            err,
        )
    }))
}

pub fn decode_capabilities() -> Result<u8, MediaLibraryError> {
    let bytes = required(call(|out, out_len, err| unsafe {
        amboss_media_library_decode_capabilities(out, out_len, err)
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ApiCall))?;
    bytes
        .first()
        .copied()
        .ok_or(MediaLibraryError::DecodeFailed(
            "decode capabilities came back empty".to_string(),
        ))
}

pub fn get_media_rendition(id: &str, receiver: u8) -> Result<Vec<u8>, MediaLibraryError> {
    let id_c = to_cstring(id)?;
    required(call(|out, out_len, err| unsafe {
        amboss_media_library_get_rendition(id_c.as_ptr(), receiver, out, out_len, err)
    }))
    .map_err(|failure| media_error(failure, MediaLibraryError::ReadFailed))
}

pub fn save_media_rendition(
    file_name: &str,
    payload: &[u8],
    album: Option<&str>,
) -> Result<SavedAnswer, MediaLibraryError> {
    let name_c = to_cstring(file_name)?;
    let album_c = album.map(to_cstring).transpose()?;
    let album_ptr = album_c
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    saved(call(|out, out_len, err| unsafe {
        amboss_media_library_save_rendition(
            name_c.as_ptr(),
            payload.as_ptr(),
            payload.len(),
            album_ptr,
            out,
            out_len,
            err,
        )
    }))
}

/// A save's answer: Swift fails one only where nothing was saved, so a
/// call that did not fail saved – whatever it answered.
fn saved(answer: Result<Option<Vec<u8>>, SwiftFailure>) -> Result<SavedAnswer, MediaLibraryError> {
    answer
        .map(|bytes| bytes.ok_or_else(|| "the Swift call answered nothing".to_string()))
        .map_err(|failure| media_error(failure, MediaLibraryError::SaveFailed))
}

fn to_cstring(value: &str) -> Result<CString, MediaLibraryError> {
    c_text(value).map_err(|failure| MediaLibraryError::ApiCall(failure.to_string()))
}

/// A typed failure as what it means; any other as the call's own error.
fn media_error(
    failure: SwiftFailure,
    fallback: fn(String) -> MediaLibraryError,
) -> MediaLibraryError {
    match failure {
        SwiftFailure::Typed { code, message } => {
            typed_failure(code, &message).unwrap_or_else(|| fallback(message))
        }
        SwiftFailure::Failed(message) => fallback(message),
    }
}

fn decode_permission_code(bytes: &[u8]) -> Result<u8, MediaLibraryError> {
    match bytes {
        [code @ 0..=4] => Ok(*code),
        [code] => Err(MediaLibraryError::DecodeFailed(format!(
            "Unknown permission code: {code}"
        ))),
        _ => Err(MediaLibraryError::DecodeFailed(format!(
            "Invalid permission payload length: {}",
            bytes.len()
        ))),
    }
}
