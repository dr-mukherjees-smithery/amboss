//! What an app's developer reads of names the shells' languages do not take:
//! the compiler's errors of an app that has some (`refused_names_app`), built
//! as an app is.

use std::fs;
use std::path::Path;
use std::process::Command;

/// The workspace of the app, its Amboss the one beside this test.
const WORKSPACE: &str = r#"
[workspace]
members = ["app_core"]
resolver = "3"

[workspace.metadata.amboss]
app_id = "ch.smithery.amboss.fixture"
"#;

fn manifest(amboss: &str) -> String {
    format!(
        r#"
[package]
name = "app_core"
version = "0.1.0"
edition = "2024"

[dependencies]
amboss = {{ package = "amboss_generator", path = "{amboss}/generator" }}
amboss_core = {{ path = "{amboss}/core" }}
bincode = "*"
log = "*"
parking_lot = "*"
rusqlite = "*"
serde = {{ version = "*", features = ["derive"] }}
thiserror = "*"
"#
    )
}

/// The errors that tell of a name, each up to where the compiler points: the
/// rest of its output – an import the app's API does not resolve, warnings –
/// is the compiler's.
fn names_told(stderr: &str) -> String {
    let mut told = String::new();
    let mut telling = false;
    for line in stderr.lines() {
        telling = telling || line.starts_with("error: the name ");
        if telling {
            told.push_str(line);
            told.push('\n');
        }
        telling = telling && !line.starts_with(" --> ");
    }
    told
}

// Scenario: an app of its own workspace names a field as flatc's Dart reader
// has one, one as a keyword of Swift, one as flatc takes it beside another,
// variants as Dart's and Kotlin's enums have members, a newtype in lower
// case, a command's parameter as the Rust layer's function and a view's as
// flatc's Dart reader has one. Its build fails; every name is told at once,
// each an error of its own: the languages, the kind of name, its file, line
// and column, and why.
#[test]
fn every_refused_name_is_told_where_it_is() {
    let amboss = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the generator is in Amboss's workspace");
    let app = Path::new(env!("CARGO_TARGET_TMPDIR")).join("refused_names_app");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/refused_names_app/src");
    let core = app.join("app_core");
    copy(&source, &core.join("src"));
    write(&app.join("Cargo.toml"), WORKSPACE);
    write(
        &core.join("Cargo.toml"),
        &manifest(&amboss.display().to_string()),
    );
    // The versions Amboss is built with: what is not in the registry's cache
    // is not fetched.
    let lock = fs::read_to_string(amboss.join("Cargo.lock")).expect("Amboss's lock file");
    write(&app.join("Cargo.lock"), &lock);

    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let build = Command::new(cargo)
        .args(["check", "--offline", "--quiet", "--color", "never"])
        .current_dir(&app)
        .env("CARGO_TARGET_DIR", app.join("target"))
        .output()
        .expect("cargo runs");

    assert!(!build.status.success(), "the app builds");
    let stderr = String::from_utf8_lossy(&build.stderr);
    let expected = "\
error: the name `reader` is taken by the generated Dart code and has to change: field `reader` of `Loan` (app_core/src/domain/loan.rs:8:9)
         flatc's Dart reader has a `reader` of its own
 --> app_core/src/api.rs:4:1
error: the name `as` is reserved in Swift and has to change: field `as` of `Loan` (app_core/src/domain/loan.rs:11:9)
         flatc's Swift code writes Swift's keyword `as` as it is
 --> app_core/src/api.rs:4:1
error: the name `copies_length` is taken by the generated Dart and Swift code and has to change: field `copies_length` of `Loan` (app_core/src/domain/loan.rs:14:9)
         clashes with field `copies` of `Loan` (app_core/src/domain/loan.rs:12:9): flatc takes the name for what it generates of `copies`
 --> app_core/src/api.rs:4:1
error: the name `index` is reserved in Dart and has to change: variant `index` of `LoanState` (app_core/src/domain/loan.rs:21:5)
         every Dart enum has a member `index`
 --> app_core/src/api.rs:4:1
error: the name `data` is reserved in Kotlin and has to change: variant `data` of `LoanState` (app_core/src/domain/loan.rs:23:5)
         a Kotlin enum has no entry of the name
 --> app_core/src/api.rs:4:1
error: the name `due` may be taken by the generated Dart, Kotlin, Rust and Swift code and has to change: newtype `due` (app_core/src/domain/loan.rs:27:12)
         its first letter is lower case, as in the fields, parameters and locals of the generated code, and it may collide with one
 --> app_core/src/api.rs:4:1
error: the name `message` is taken by the generated Rust code and has to change: parameter `message` of `ShelfModel::lend` (app_core/src/domain/shelf_model.rs:21:9)
         the Rust typed layer calls its `message`, which the parameter would hide
 --> app_core/src/api.rs:4:1
error: the name `reader` is taken by the generated Dart code and has to change: parameter `reader` of the view `until` (app_core/src/views.rs:6:34)
         flatc's Dart reader has a `reader` of its own
 --> app_core/src/api.rs:4:1
";
    assert_eq!(names_told(&stderr), expected, "{stderr}");
}

/// The folder's files, as they are, in `to`.
fn copy(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).expect("the app's sources") {
        let entry = entry.expect("an entry of the app's sources");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            let content = fs::read_to_string(entry.path()).expect("a source");
            write(&target, &content);
        }
    }
}

fn write(path: &Path, content: &str) {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).expect("the app's folder");
    }
    fs::write(path, content).expect("a file of the app");
}
