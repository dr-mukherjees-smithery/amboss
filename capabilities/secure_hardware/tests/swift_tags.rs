//! The list of tags Swift makes (`swift/ListedTags.swift`), compiled and run
//! as it is – on a Mac, with the compiler the crate's build takes for iOS
//! (`SWIFTC`, else `xcrun swiftc`). The bytes are the wire of `tags_of`;
//! Kotlin's are `KeyTagsTest.kt`'s.

#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;

/// What the program in `tests/swift` prints.
fn answers() -> Vec<String> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let program = Path::new(env!("CARGO_TARGET_TMPDIR")).join("listed-tags");
    let mut swiftc = match std::env::var_os("SWIFTC") {
        Some(swiftc) => Command::new(swiftc),
        None => {
            let mut xcrun = Command::new("xcrun");
            xcrun.arg("swiftc");
            xcrun
        }
    };
    let sources: [PathBuf; 2] = [
        here.join("swift/ListedTags.swift"),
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

/// The tags, each ended by a zero byte, as hex.
fn list(tags: &[&str]) -> String {
    tags.iter()
        .flat_map(|tag| [tag.as_bytes(), &[0]].concat())
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// Scenario: the keychain holds keys of earlier runs, the device's, others'
// of any name. Listed are those that begin with the prefix, byte for byte:
// what is no text, only looks alike or holds a zero byte – which would end a
// tag – is not.
#[test]
fn the_tags_that_begin_so_are_listed() {
    assert_eq!(
        answers(),
        [
            "none ".to_string(),
            "others ".to_string(),
            format!(
                "listed {}",
                list(&["app.ephemeral.2", "app.ephemeral.1", "app.ephemeral."])
            ),
            format!("no text {}", list(&["app.ephemeral.1"])),
            format!("a zero byte {}", list(&["app.ephemeral.2"])),
            format!("as bytes {}", list(&["\u{e9}.1"])),
        ]
    );
}
