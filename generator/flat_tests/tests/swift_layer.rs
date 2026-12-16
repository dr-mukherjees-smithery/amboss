//! The fixture's Swift typed layer – written by the app's codegen step,
//! beside flatc's Swift code of its schema, compiled against
//! FlatBuffers-Swift and run – against the fixture's core: the core reads
//! what the layer sends. FlatBuffers-Swift writes a table without fields
//! with a vtable of 2 bytes (flatc's other builders write 4), so a command
//! without fields and a union's member without fields are what this checks.
//! The Swift side is `tests/swift/main.swift`; what it wrote with
//! FlatBuffers-Swift 25.9.23 is kept beside it (`tests/swift/clear.bin`,
//! `label.bin`), read by the core here and by the Kotlin layer
//! (`tests/kotlin_layer.rs`) where no Swift compiler is.
//!
//! FlatBuffers-Swift's sources are SwiftPM's checkout of the version flatc
//! is, 25.9.23, which `tests/swift/Package.swift` pins:
//! `xcrun swift package resolve --package-path generator/flat_tests/tests/swift`
//! fetches it once (`tests/swift/.build/checkouts`, gitignored); else
//! `FLATBUFFERS_SWIFT_SOURCES`, the `swift/Sources` of a checkout of that
//! version. Skipped where a tool is not found – the Swift compiler
//! (`SWIFTC`, else `xcrun swiftc`, else `swiftc` on the path), those
//! sources, flatc 25.9.23 on the path –, saying so past the test harness's
//! capture, with what fetches it.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use amboss_flat_fixture::api::{Events, ShelfModelCommand, ViewsQueryOutcome};
use amboss_flat_fixture::domain::shelf_model::{BookId, Cover, Spot};
use generate_core_api_macro::codegen::{SwiftFiles, write_swift};

mod phrasing;
use phrasing::FixturePhrasing;

mod case;

/// The fixture app's core crate, beside this one.
fn fixture_crate() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../flat_fixture")
}

/// A folder of its own below the target's temporary directory, empty.
fn fresh_folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder of the test's own");
    folder
}

/// The file `name` in a folder of the path.
fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(|file| file.is_file())
}

/// What compiling and running the Swift takes.
struct SwiftTools {
    /// The compiler, and the arguments before its own (`xcrun swiftc`).
    swiftc: (PathBuf, Vec<String>),
    sources: PathBuf,
}

impl SwiftTools {
    fn found() -> Result<Self, String> {
        if cfg!(flatc_missing) {
            return Err("no flatc 25.9.23 on the path".to_string());
        }
        let swiftc = match std::env::var_os("SWIFTC") {
            Some(swiftc) => (PathBuf::from(swiftc), Vec::new()),
            None => on_path("xcrun")
                .map(|xcrun| (xcrun, vec!["swiftc".to_string()]))
                .or_else(|| on_path("swiftc").map(|swiftc| (swiftc, Vec::new())))
                .ok_or("no Swift compiler: set SWIFTC or put `xcrun` or `swiftc` on the path")?,
        };
        let sources = Some(swift_side().join(".build/checkouts/flatbuffers/swift/Sources"))
            .into_iter()
            .chain(std::env::var_os("FLATBUFFERS_SWIFT_SOURCES").map(PathBuf::from))
            .find(|sources| sources.join("FlatBuffers").is_dir() && sources.join("Common").is_dir())
            .ok_or_else(|| {
                format!(
                    "no FlatBuffers-Swift 25.9.23: fetch it with `xcrun swift package resolve \
                     --package-path {}` (or set FLATBUFFERS_SWIFT_SOURCES to the `swift/Sources` \
                     of a checkout of flatbuffers 25.9.23)",
                    swift_side().display()
                )
            })?;
        Ok(Self { swiftc, sources })
    }

    /// The compiler with `arguments`, its output on failure.
    fn compile(&self, what: &str, arguments: &[&std::ffi::OsStr]) {
        let compiled = Command::new(&self.swiftc.0)
            .args(&self.swiftc.1)
            .args(arguments)
            .output()
            .expect("the Swift compiler runs");
        assert!(
            compiled.status.success(),
            "swiftc refused {what}:\n{}{}",
            String::from_utf8_lossy(&compiled.stdout),
            String::from_utf8_lossy(&compiled.stderr)
        );
    }

    /// FlatBuffers-Swift's target `name` as a library in `lib`, linked
    /// against `links`.
    fn library(&self, name: &str, lib: &Path, links: &[&str]) {
        let library = lib.join(format!("lib{name}.dylib"));
        let module = lib.join(format!("{name}.swiftmodule"));
        let mut arguments: Vec<std::ffi::OsString> = [
            "-emit-library",
            "-emit-module",
            "-parse-as-library",
            "-module-name",
            name,
        ]
        .iter()
        .map(Into::into)
        .collect();
        arguments.extend(["-o".into(), library.into_os_string()]);
        arguments.extend(["-emit-module-path".into(), module.into_os_string()]);
        arguments.extend(["-I".into(), lib.as_os_str().to_owned()]);
        arguments.extend(["-L".into(), lib.as_os_str().to_owned()]);
        arguments.extend(links.iter().map(|link| format!("-l{link}").into()));
        arguments.extend(
            swift_files(&self.sources.join(name))
                .into_iter()
                .map(PathBuf::into_os_string),
        );
        let arguments: Vec<&std::ffi::OsStr> = arguments.iter().map(|a| a.as_os_str()).collect();
        self.compile(name, &arguments);
    }
}

/// Says the test is skipped, and why, on the process's standard error
/// itself: the harness captures `eprintln!` of a test that passes.
fn skipped(why: &str) {
    let _ = writeln!(
        std::io::stderr(),
        "swift_layer: the Swift layer is NOT compiled and run – {why}"
    );
}

/// The `.swift` files of `folder`, in their order.
fn swift_files(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .expect("a folder of Swift sources")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "swift")
        })
        .collect();
    files.sort();
    files
}

/// The phrases' part of the fixture's catalog (`flat_fixture/locales`):
/// the union its worded type crosses as.
fn phrases_part() -> amboss_schema::Schema {
    amboss_i18n_catalog::read_locales(&fixture_crate().join("locales"))
        .unwrap_or_else(|error| panic!("the fixture's catalog: {error}"))
        .schema_part()
        .unwrap_or_else(|error| panic!("the fixture's phrases' part: {error}"))
}

/// The folder of the Swift side and of the bytes it wrote.
fn swift_side() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/swift")
}

/// The covers `label.bin` sends.
fn covers() -> HashMap<String, Vec<Cover>> {
    HashMap::from([(
        "top".to_string(),
        vec![Cover::Plain, Cover::Printed("red".to_string())],
    )])
}

/// The labels `unordered.bin` sends, as the core holds them.
fn unordered_labels() -> HashMap<Spot, String> {
    HashMap::from([
        (Spot { row: 9, column: 1 }, "c".to_string()),
        (Spot { row: 1, column: 2 }, "a".to_string()),
        (Spot { row: 5, column: 5 }, "b".to_string()),
    ])
}

/// The ids `unordered.bin` sends, as the core holds them.
fn unordered_ids() -> HashSet<BookId> {
    HashSet::from([BookId(500), BookId(3), BookId(70_000), BookId(7)])
}

/// The core reads the two calls the Swift side wrote into `folder`.
fn read_as_sent(folder: &Path) {
    assert!(matches!(
        command_in(folder, "clear.bin"),
        ShelfModelCommand::Clear
    ));
    match command_in(folder, "label.bin") {
        ShelfModelCommand::Label(labels, ids, sent) => {
            assert_eq!(labels, HashMap::new());
            assert_eq!(ids, HashSet::new());
            assert_eq!(sent, covers());
        }
        other => panic!("label.bin holds no label: {other:?}"),
    }
}

// Scenario: the bytes the Swift layer sent, kept – a command without
// fields, a union's member without fields, each a table whose vtable
// FlatBuffers-Swift writes as its length alone –, read by the core as the
// calls they name, no Swift compiler needed.
#[test]
fn the_core_reads_the_bytes_the_swift_layer_sent() {
    read_as_sent(&swift_side());
}

/// The command the Swift side wrote into `file`, as the core reads it.
fn command_in(folder: &Path, file: &str) -> ShelfModelCommand {
    let bytes = std::fs::read(folder.join(file))
        .unwrap_or_else(|error| panic!("the Swift side wrote no {file}: {error}"));
    match Events::from_flat(&bytes) {
        Ok(Events::ShelfModelCommand(command)) => *command,
        other => panic!("{file} holds no command of the shelf: {other:?}"),
    }
}

// Scenario: the Swift layer, compiled beside flatc's code against
// FlatBuffers-Swift and run, sends `clear` – a command without fields –
// and `label` holding `Cover::Plain` – a union's member without fields –,
// each a table whose vtable FlatBuffers-Swift writes as its length alone;
// the core reads each as the call it names, and they are the bytes kept.
// A `label` of a set and a map, written in the order Swift's `Set` and
// `Dictionary` hand them (no order of their own), reads as that set and
// that map.
// The layer compiles with the phrases' part merged in, its `CorePhrase`
// the type a worded value is read as.
// The case of withheld values the core wrote is read whole – the Swift side
// sends it back, and the core reads it as it was –; interpolated,
// described, reflected, dumped, mirrored and printed, in what holds it and
// in a result too, each withheld value is its type's name and "withheld".
#[test]
fn the_core_reads_what_the_swift_layer_sends() {
    let tools = match SwiftTools::found() {
        Ok(tools) => tools,
        Err(why) => {
            skipped(&why);
            return;
        }
    };
    let folder = fresh_folder("swift_layer");
    let source = folder.join("src");
    let fbs = folder.join("fixture.fbs");
    let layer = write_swift(
        &fixture_crate(),
        Some(phrases_part()),
        &SwiftFiles {
            fbs: &fbs,
            swift: &source,
        },
    )
    .unwrap_or_else(|error| panic!("the fixture's Swift layer: {error}"));
    let flatc = Command::new("flatc")
        .arg("--swift")
        .arg("-o")
        .arg(&source)
        .arg(&fbs)
        .status()
        .expect("flatc runs");
    assert!(flatc.success(), "flatc refused {}", fbs.display());
    let main = source.join("main.swift");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/swift/main.swift"),
        &main,
    )
    .expect("the Swift side is copied beside the layer");

    let lib = folder.join("lib");
    std::fs::create_dir_all(&lib).expect("the libraries' folder");
    tools.library("Common", &lib, &[]);
    tools.library("FlatBuffers", &lib, &["Common"]);
    let program = folder.join("round_trip");
    let generated = source.join("fixture_generated.swift");
    tools.compile(
        "the layer",
        &[
            "-module-name".as_ref(),
            "Fixture".as_ref(),
            "-I".as_ref(),
            lib.as_os_str(),
            "-L".as_ref(),
            lib.as_os_str(),
            "-lFlatBuffers".as_ref(),
            "-lCommon".as_ref(),
            "-Xlinker".as_ref(),
            "-rpath".as_ref(),
            "-Xlinker".as_ref(),
            lib.as_os_str(),
            "-o".as_ref(),
            program.as_os_str(),
            generated.as_os_str(),
            layer.as_os_str(),
            main.as_os_str(),
        ],
    );
    let bytes = folder.join("bytes");
    std::fs::create_dir_all(&bytes).expect("the bytes' folder");
    std::fs::write(
        bytes.join("wall_case.bin"),
        ViewsQueryOutcome::WallCase(Some(case::case())).to_flat(&FixturePhrasing),
    )
    .expect("the case the core wrote");
    let ran = Command::new(&program)
        .arg(&bytes)
        .output()
        .expect("the Swift side runs");
    assert!(
        ran.status.success(),
        "the Swift side failed:\n{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    println!("{}", String::from_utf8_lossy(&ran.stdout));

    read_as_sent(&bytes);
    match command_in(&bytes, "unordered.bin") {
        ShelfModelCommand::Label(labels, ids, covers) => {
            assert_eq!(labels, unordered_labels());
            assert_eq!(ids, unordered_ids());
            assert_eq!(covers, HashMap::new());
        }
        other => panic!("unordered.bin holds no label: {other:?}"),
    }
    match command_in(&bytes, "seal_case.bin") {
        ShelfModelCommand::SealCase(case, key, spares, access) => {
            assert!(case == case::case(), "the case is sent as another");
            assert!(key == case::key() && spares == [case::key()]);
            assert!(access == Some(case.access));
        }
        other => panic!("seal_case.bin holds no seal_case: {other:?}"),
    }
    let printed = std::fs::read_to_string(bytes.join("printed.txt")).expect("what Swift printed");
    case::assert_withheld(&printed);
    for file in ["clear.bin", "label.bin"] {
        assert_eq!(
            std::fs::read(bytes.join(file)).expect("the Swift side's bytes"),
            std::fs::read(swift_side().join(file)).expect("the kept bytes"),
            "the Swift layer writes other bytes for {file} than tests/swift/ keeps: copy {} there",
            bytes.join(file).display()
        );
    }
}
