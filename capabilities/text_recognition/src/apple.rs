//! Vision on Apple platforms (`swift/TextRecognition.swift`).

use std::ffi::c_char;

use amboss_ffi_apple::{SwiftFailure, c_text, call, required};

unsafe extern "C" {
    fn amboss_text_recognition_recognize(
        strokes_json: *const c_char,
        languages_json: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
}

/// The lines Vision reads in the strokes, as JSON.
pub fn recognize(strokes_json: &str, languages_json: &str) -> Result<Vec<u8>, SwiftFailure> {
    let strokes = c_text(strokes_json)?;
    let languages = c_text(languages_json)?;
    // SAFETY: both texts outlive the call; Swift writes only through the
    // out-pointers `call` hands it.
    required(call(|out, out_len, err| unsafe {
        amboss_text_recognition_recognize(strokes.as_ptr(), languages.as_ptr(), out, out_len, err)
    }))
}
