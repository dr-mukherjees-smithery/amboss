//! TextKit on Apple platforms (`swift/TextMeasure.swift`).

use std::ffi::c_char;

use amboss_ffi_apple::{SwiftFailure, c_text, call, required};

use crate::TextMeasureError;

unsafe extern "C" {
    fn amboss_text_measure_line_ends(
        request_json: *const c_char,
        out: *mut *mut u8,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> i32;
}

/// The typed failure `TextMeasure.swift` answers (`ambossFailWith`): the
/// font's name as its message.
const UNKNOWN_FONT: u32 = 0;

/// The line ends TextKit lays the request out with, as JSON.
pub fn line_ends(request_json: &str) -> Result<Vec<u8>, TextMeasureError> {
    let request =
        c_text(request_json).map_err(|error| TextMeasureError::Unavailable(error.to_string()))?;
    // SAFETY: the text outlives the call; Swift writes only through the
    // out-pointers `call` hands it.
    required(call(|out, out_len, err| unsafe {
        amboss_text_measure_line_ends(request.as_ptr(), out, out_len, err)
    }))
    .map_err(|failure| match failure {
        SwiftFailure::Typed {
            code: UNKNOWN_FONT,
            message,
        } => TextMeasureError::UnknownFont(message),
        other => TextMeasureError::Unavailable(other.to_string()),
    })
}
