//! What Swift answers of a save that happened (`swift/SavedAnswer.swift`),
//! compiled and run as it is – on a Mac, with the compiler the crate's build
//! takes for iOS (`SWIFTC`, else `xcrun swiftc`). The bytes are the wire of
//! `decode_saved`; Kotlin's are `SavedAnswerTest.kt`'s.

#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;

/// What the program in `tests/swift` prints.
fn answers() -> Vec<String> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let program = Path::new(env!("CARGO_TARGET_TMPDIR")).join("saved-answer");
    let mut swiftc = match std::env::var_os("SWIFTC") {
        Some(swiftc) => Command::new(swiftc),
        None => {
            let mut xcrun = Command::new("xcrun");
            xcrun.arg("swiftc");
            xcrun
        }
    };
    let sources: [PathBuf; 3] = [
        here.join("../ffi/apple/swift/Results.swift"),
        here.join("swift/SavedAnswer.swift"),
        here.join("tests/swift/main.swift"),
    ];
    let compiled = swiftc
        .args(&sources)
        .arg("-o")
        .arg(&program)
        .output()
        .expect("the Swift compiler runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let ran = Command::new(&program).output().expect("the program runs");
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8_lossy(&ran.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

/// `[0 u32][id string][reason string]`.
fn unread(id: &str, reason: &str) -> String {
    let text = |text: &str| {
        let len = u32::try_from(text.len()).expect("a short text");
        [len.to_be_bytes().as_slice(), text.as_bytes()].concat()
    };
    let bytes = [vec![0; 4], text(id), text(reason)].concat();
    hex(&bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

// Scenario: Photos saved a photo. Read back it is answered as its asset;
// not found again – the app may only add – it is answered as saved, with the
// id Photos gave it; given no id it is answered as saved, and nothing is
// looked for. No answer is a failure: the status is 0, the error is not
// written.
#[test]
fn a_saved_photo_is_answered_as_saved() {
    assert_eq!(
        answers(),
        [
            format!("read 0 {} no error", hex(b"the asset of photo-1")),
            format!(
                "unread 0 {} no error",
                unread("photo-1", "Photos does not show the saved asset")
            ),
            format!(
                "unnamed 0 {} no error",
                unread("", "Photos gave the saved asset no id")
            ),
        ]
    );
}
