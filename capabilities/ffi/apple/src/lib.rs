//! The Rust side of Amboss's Swift calls on Apple platforms (iOS devices and
//! simulators, macOS, Mac Catalyst). `swift/` holds the Swift every
//! capability's module shares (`Results.swift`); each capability crate's
//! build script compiles it into its own module (`amboss_ffi_apple_build`).
//!
//! One convention for every call, without a C header to keep in sync:
//! `amboss_<cap>_<fn>(args…, out, out_len, err) -> i32`.
//! - `0`: answered; `out` / `out_len` hold the bytes (maybe none).
//! - `1`: failed; `err` holds the message.
//! - `2`: absent (no key, no secret); nothing is written.
//! - `16 + n`: the capability's typed failure `n`; `err` holds the message.
//!
//! Both buffers are `malloc`ed by Swift; [`call`] frees them. Up-calls
//! (Swift into Rust) take plain C arguments and return nothing.

use std::ffi::CString;
#[cfg(any(test, target_os = "ios", target_os = "macos"))]
use std::ffi::{CStr, c_char, c_void};
use std::fmt;

const ANSWERED: i32 = 0;
const FAILED: i32 = 1;
const ABSENT: i32 = 2;
/// A status from here on is the capability's typed failure `status - 16`.
const TYPED: i32 = 16;

/// Why a Swift call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwiftFailure {
    /// Status `1`, or a status Swift never sends: the message.
    Failed(String),
    /// Status `16 + code`: the capability's typed failure `code`.
    Typed { code: u32, message: String },
}

impl fmt::Display for SwiftFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(message) | Self::Typed { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for SwiftFailure {}

/// A capability that reports failures as text takes the message.
impl From<SwiftFailure> for String {
    fn from(failure: SwiftFailure) -> Self {
        failure.to_string()
    }
}

/// What a status and the buffers Swift wrote mean: the bytes, nothing, or
/// the failure.
pub fn decode(
    status: i32,
    out: Option<Vec<u8>>,
    err: Option<String>,
) -> Result<Option<Vec<u8>>, SwiftFailure> {
    let message = || {
        err.clone()
            .unwrap_or_else(|| format!("the Swift call failed (status {status})"))
    };
    match status {
        ANSWERED => Ok(Some(out.unwrap_or_default())),
        ABSENT => Ok(None),
        FAILED => Err(SwiftFailure::Failed(message())),
        typed if typed >= TYPED => Err(SwiftFailure::Typed {
            code: typed.abs_diff(TYPED),
            message: message(),
        }),
        unknown => Err(SwiftFailure::Failed(format!(
            "the Swift call answered the unknown status {unknown}: {}",
            message()
        ))),
    }
}

/// An answer that must be there: absent is a failure.
pub fn required(answer: Result<Option<Vec<u8>>, SwiftFailure>) -> Result<Vec<u8>, SwiftFailure> {
    answer.and_then(|bytes| {
        bytes.ok_or_else(|| SwiftFailure::Failed("the Swift call answered nothing".to_string()))
    })
}

/// A yes / no answer: one byte, 1 for yes.
pub fn yes(bytes: &[u8]) -> bool {
    bytes == [1]
}

/// A text for Swift; a NUL inside it is the caller's error.
pub fn c_text(text: &str) -> Result<CString, SwiftFailure> {
    CString::new(text).map_err(|_| SwiftFailure::Failed(format!("`{text}` holds a NUL byte")))
}

/// Calls `swift` with the out-pointers, takes the buffers it wrote and frees
/// them.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub fn call(
    swift: impl FnOnce(*mut *mut u8, *mut usize, *mut *mut c_char) -> i32,
) -> Result<Option<Vec<u8>>, SwiftFailure> {
    // SAFETY: both buffers were `malloc`ed by Swift and are handed over.
    call_with(swift, |buffer| unsafe { libc::free(buffer) })
}

/// [`call`] with the `free` to hand the buffers back with.
#[cfg(any(test, target_os = "ios", target_os = "macos"))]
fn call_with(
    swift: impl FnOnce(*mut *mut u8, *mut usize, *mut *mut c_char) -> i32,
    free: impl Fn(*mut c_void),
) -> Result<Option<Vec<u8>>, SwiftFailure> {
    let mut out: *mut u8 = std::ptr::null_mut();
    let mut out_len: usize = 0;
    let mut err: *mut c_char = std::ptr::null_mut();
    let status = swift(&mut out, &mut out_len, &mut err);
    let bytes = (!out.is_null()).then(|| {
        // SAFETY: Swift wrote `out_len` bytes into `out`; read once, freed
        // right after.
        let copied = unsafe { std::slice::from_raw_parts(out, out_len) }.to_vec();
        free(out.cast());
        copied
    });
    let message = (!err.is_null()).then(|| {
        // SAFETY: Swift wrote a NUL-terminated string into `err`; read
        // once, freed right after.
        let text = unsafe { CStr::from_ptr(err) }
            .to_string_lossy()
            .into_owned();
        free(err.cast());
        text
    });
    decode(status, bytes, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    // Scenario: each status means what Swift writes; an error without a
    // message still says that the call failed; a typed failure keeps its
    // code and message.
    #[test]
    fn each_status_means_what_swift_writes() {
        assert_eq!(decode(0, Some(vec![1, 2]), None), Ok(Some(vec![1, 2])));
        assert_eq!(decode(0, None, None), Ok(Some(vec![])));
        assert_eq!(decode(2, None, None), Ok(None));
        assert_eq!(
            decode(1, None, Some("denied".to_string())),
            Err(SwiftFailure::Failed("denied".to_string()))
        );
        assert_eq!(
            decode(1, None, None),
            Err(SwiftFailure::Failed(
                "the Swift call failed (status 1)".to_string()
            ))
        );
        assert_eq!(
            decode(19, None, Some("powered off".to_string())),
            Err(SwiftFailure::Typed {
                code: 3,
                message: "powered off".to_string()
            })
        );
        assert_eq!(
            decode(7, None, Some("odd".to_string())),
            Err(SwiftFailure::Failed(
                "the Swift call answered the unknown status 7: odd".to_string()
            ))
        );
        assert_eq!(
            required(decode(2, None, None)),
            Err(SwiftFailure::Failed(
                "the Swift call answered nothing".to_string()
            ))
        );
        assert!(yes(&[1]));
        assert!(!yes(&[0]));
        assert!(!yes(&[]));
    }

    // Scenario: Swift writes an answer and a message; both are read, and
    // each buffer is freed exactly once.
    #[test]
    fn both_buffers_are_freed_once() {
        let answer = Box::into_raw(Box::new([7u8, 8, 9])).cast::<u8>();
        let message = CString::new("typed")
            .map(CString::into_raw)
            .expect("no NUL");
        let freed = RefCell::new(Vec::new());
        let result = call_with(
            |out, out_len, err| {
                // SAFETY: the out-pointers are valid for the call.
                unsafe {
                    *out = answer;
                    *out_len = 3;
                    *err = message;
                }
                ANSWERED
            },
            |buffer| freed.borrow_mut().push(buffer),
        );
        assert_eq!(result, Ok(Some(vec![7, 8, 9])));
        assert_eq!(*freed.borrow(), vec![answer.cast(), message.cast()]);
        // SAFETY: the test made both and nothing freed them.
        unsafe {
            drop(Box::from_raw(answer.cast::<[u8; 3]>()));
            drop(CString::from_raw(message));
        }
    }

    // Scenario: a NUL inside a text for Swift is refused, not cut.
    #[test]
    fn a_text_with_a_nul_is_refused() {
        assert!(c_text("app.example").is_ok());
        assert!(c_text("app\0example").is_err());
    }
}
