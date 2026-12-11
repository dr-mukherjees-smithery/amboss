//! The fixture's Dart typed layer – written by the app's codegen step with
//! the phrases' part, beside the readers `flatc --dart` 25.9.23 writes of
//! its schema, and the catalog's `phrase_text.dart` over its `TextPhrase` –
//! analysed and run against the fixture's core: the layer reads what the
//! core writes, the core reads what it sends. The Dart side is
//! `tests/dart/main.dart`; `phrase_text.dart`'s `AppLocalizations`, which
//! Flutter's gen-l10n writes in an app, is `dynamic` here.
//!
//! Skipped where a tool is not found – `dart` (`DART`, else on the path),
//! flatc 25.9.23 on the path, the package `flat_buffers` 25.9.23 in the
//! pub cache (`dart pub cache add flat_buffers --version 25.9.23` fetches
//! it) –, saying so past the test harness's capture.

mod phrasing;
use phrasing::FixturePhrasing;

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use amboss_flat_fixture::api::{Events, QueryOutcome, ShelfModelCommand, ViewsQueryOutcome};
use amboss_flat_fixture::domain::shelf_model::{BookId, Cover, Kind, ShelfNotice, Spot, Title};
use amboss_flat_fixture::views::{NoticesView, ShelfView, Told};
use amboss_i18n_catalog::TypedFlutterImports;
use generate_core_api_macro::codegen::{DartFiles, write_flutter};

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

/// The phrases' part of the fixture's catalog (`flat_fixture/locales`):
/// the union its worded type crosses as.
fn phrases_part() -> amboss_schema::Schema {
    amboss_i18n_catalog::read_locales(&fixture_crate().join("locales"))
        .unwrap_or_else(|error| panic!("the fixture's catalog: {error}"))
        .schema_part()
        .unwrap_or_else(|error| panic!("the fixture's phrases' part: {error}"))
}

/// Says the test is skipped, and why, on the process's standard error
/// itself: the harness captures `eprintln!` of a test that passes.
fn skipped(why: &str) {
    let _ = writeln!(
        std::io::stderr(),
        "dart_layer: the Dart layer is NOT analysed and run – {why}"
    );
}

/// `dart` with `arguments` in `folder`, its output.
fn dart(dart: &Path, folder: &Path, arguments: &[&std::ffi::OsStr]) -> Output {
    Command::new(dart)
        .args(arguments)
        .current_dir(folder)
        .output()
        .expect("dart runs")
}

/// What `output` printed, both streams.
fn printed(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The shelf view as the core holds it – as `main.dart` checks it.
fn shelf() -> ShelfView {
    ShelfView {
        books: Vec::new(),
        labels: HashMap::from([
            (Spot { row: 2, column: 1 }, "poems".to_string()),
            (Spot { row: 1, column: 9 }, "novels".to_string()),
        ]),
        by_id: HashMap::new(),
        ids: HashSet::from([BookId(7), BookId(3)]),
        spots: HashSet::from([Spot { row: 1, column: 9 }]),
        kinds: [(Kind::Poem, 1), (Kind::Essay, 0)].into_iter().collect(),
        title: Title::try_new(" Shelf ".to_string()).ok(),
        covers_by_shelf: HashMap::from([(
            "top".to_string(),
            vec![Cover::Plain, Cover::Printed("red".to_string())],
        )]),
    }
}

/// What the shelf told – as `main.dart` reads it, each notice its phrase.
fn notices() -> NoticesView {
    let shelved = ShelfNotice::Shelved {
        title: "Emma".to_string(),
        count: 3,
    };
    NoticesView {
        told: vec![shelved.clone(), ShelfNotice::Emptied],
        latest: Some(ShelfNotice::Emptied),
        first: Some(Told {
            notice: shelved,
            position: 1,
        }),
        count: 2,
    }
}

/// The command the Dart side wrote into `file`, as the core reads it.
fn command_in(folder: &Path, file: &str) -> ShelfModelCommand {
    let bytes = std::fs::read(folder.join(file))
        .unwrap_or_else(|error| panic!("the Dart side wrote no {file}: {error}"));
    match Events::from_flat(&bytes) {
        Ok(Events::ShelfModelCommand(command)) => *command,
        other => panic!("{file} holds no command of the shelf: {other:?}"),
    }
}

// Scenario: the fixture's Dart layer, with the phrases' part merged in,
// beside flatc's readers of its schema and the catalog's `phrase_text.dart`
// over its `TextPhrase`, is analysed: no error, no warning, no hint. Run,
// it reads the shelf the core wrote – maps and sets keyed by a struct, by
// a type deriving `Ord`, by an enum – and the notices, each its phrase,
// worded through `phrase_text.dart` by its key and values; it sends
// `clear` and a `label` of a set and a map written in the order Dart's
// `Set` and `Map` hand them (unsorted), which the core reads as that set
// and that map. It sends a title longer than a spine: the core's reader
// refuses it – the title's validating function, with its error –, the
// app's wording makes its phrase, and Dart, run again, reads the phrase the
// shell shows (a `PhraseMessage`) with its value and words it by its key.
#[test]
fn the_dart_layer_is_analysed_and_the_core_reads_what_it_sends() {
    if cfg!(flatc_missing) {
        skipped("no flatc 25.9.23 on the path");
        return;
    }
    let Some(dart_tool) = std::env::var_os("DART")
        .map(PathBuf::from)
        .or_else(|| on_path("dart"))
    else {
        skipped("no Dart SDK: set DART or put `dart` on the path");
        return;
    };
    let folder = fresh_folder("dart_layer");
    let lib = folder.join("lib");
    let fbs = folder.join("fixture.fbs");
    let layer = write_flutter(
        &fixture_crate(),
        Some(phrases_part()),
        &DartFiles {
            fbs: &fbs,
            dart: &lib,
        },
    )
    .unwrap_or_else(|error| panic!("the fixture's Dart layer: {error}"));
    let flatc = Command::new("flatc")
        .arg("--dart")
        .arg("-o")
        .arg(&lib)
        .arg(&fbs)
        .status()
        .expect("flatc runs");
    assert!(flatc.success(), "flatc refused {}", fbs.display());
    let catalog = amboss_i18n_catalog::read_locales(&fixture_crate().join("locales"))
        .unwrap_or_else(|error| panic!("the fixture's catalog: {error}"));
    let phrase_text = catalog.flutter_typed_phrase_dart(
        "flat_fixture/locales",
        &TypedFlutterImports {
            layer: "fixture.dart",
            l10n: "l10n.dart",
        },
    );
    std::fs::write(lib.join("phrase_text.dart"), phrase_text).expect("phrase_text.dart");
    std::fs::write(
        lib.join("l10n.dart"),
        "// What gen-l10n writes in an app: a class of a method per text.\n\
         typedef AppLocalizations = dynamic;\n",
    )
    .expect("l10n.dart");
    std::fs::write(
        folder.join("pubspec.yaml"),
        "name: fixture_dart\npublish_to: none\nenvironment:\n  sdk: ^3.5.0\n\
         dependencies:\n  flat_buffers: 25.9.23\n",
    )
    .expect("pubspec.yaml");
    let bin = folder.join("bin");
    std::fs::create_dir_all(&bin).expect("the program's folder");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dart/main.dart"),
        bin.join("main.dart"),
    )
    .expect("the Dart side is copied beside the layer");

    let got = dart(
        &dart_tool,
        &folder,
        &["pub".as_ref(), "get".as_ref(), "--offline".as_ref()],
    );
    if !got.status.success() {
        skipped(&format!(
            "no flat_buffers 25.9.23 in the pub cache – fetch it with \
             `dart pub cache add flat_buffers --version 25.9.23`:\n{}",
            printed(&got)
        ));
        return;
    }
    let analysed = dart(
        &dart_tool,
        &folder,
        &[
            "analyze".as_ref(),
            "--fatal-infos".as_ref(),
            layer.as_os_str(),
            lib.join("phrase_text.dart").as_os_str(),
            bin.join("main.dart").as_os_str(),
        ],
    );
    assert!(
        analysed.status.success(),
        "dart analyze finds problems in the layer:\n{}",
        printed(&analysed)
    );

    let bytes = folder.join("bytes");
    std::fs::create_dir_all(&bytes).expect("the bytes' folder");
    let shelf = QueryOutcome::ViewsQueryOutcome(ViewsQueryOutcome::Shelf(shelf()))
        .to_flat()
        .expect("the shelf crosses");
    std::fs::write(bytes.join("shelf.bin"), shelf).expect("shelf.bin");
    std::fs::write(
        bytes.join("notices.bin"),
        ViewsQueryOutcome::Notices(notices()).to_flat(&FixturePhrasing),
    )
    .expect("notices.bin");
    let ran = dart(
        &dart_tool,
        &folder,
        &["run".as_ref(), "bin/main.dart".as_ref(), bytes.as_os_str()],
    );
    assert!(
        ran.status.success(),
        "the Dart side failed:\n{}",
        printed(&ran)
    );
    println!("{}", printed(&ran));

    assert!(matches!(
        command_in(&bytes, "clear.bin"),
        ShelfModelCommand::Clear
    ));
    match command_in(&bytes, "unordered.bin") {
        ShelfModelCommand::Label(labels, ids, covers) => {
            assert_eq!(
                labels,
                HashMap::from([
                    (Spot { row: 9, column: 1 }, "c".to_string()),
                    (Spot { row: 1, column: 2 }, "a".to_string()),
                    (Spot { row: 5, column: 5 }, "b".to_string()),
                ])
            );
            assert_eq!(
                ids,
                HashSet::from([BookId(500), BookId(3), BookId(70_000), BookId(7)])
            );
            assert_eq!(covers, HashMap::new());
        }
        other => panic!("unordered.bin holds no label: {other:?}"),
    }

    let long_title =
        std::fs::read(bytes.join("long_title.bin")).expect("the Dart side wrote long_title.bin");
    let Err(refused) = Events::from_flat(&long_title) else {
        panic!("a title longer than a spine is read");
    };
    let phrase = phrasing::refusal(&refused).expect("a refusal the user can answer");
    std::fs::write(
        bytes.join("title_refused.bin"),
        amboss_i18n::to_flat(&phrase),
    )
    .expect("title_refused.bin");
    let ran = dart(
        &dart_tool,
        &folder,
        &[
            "run".as_ref(),
            "bin/main.dart".as_ref(),
            bytes.as_os_str(),
            "refused".as_ref(),
        ],
    );
    assert!(
        ran.status.success(),
        "the Dart side failed to read the refusal:\n{}",
        printed(&ran)
    );
    println!("{}", printed(&ran));
}
