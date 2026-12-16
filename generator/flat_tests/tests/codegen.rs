//! The app's codegen step (`generate_core_api_macro::codegen`) on the
//! fixture's crate: it reads the crate as `generate_core_api` read it at the
//! fixture's build, so the schema it emits for the shells is the one the
//! generated Rust writers and readers hold to (`FLAT_SCHEMA`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use amboss_flat_fixture::api::FLAT_SCHEMA;
use amboss_schema::dart::flatc_dart_file;
use amboss_schema::swift::flatc_swift_file;
use amboss_schema::{
    CrossingType, DartFiles, Field, FlatType, KotlinFiles, Mapped, Origin, RustFiles, Schema,
    Shape, SwiftFiles, Text, emit_dart, emit_fbs, emit_kotlin, emit_rust, emit_swift,
};
use generate_core_api_macro::codegen::{
    CodegenError, app_schema, write_flutter, write_kotlin, write_rust, write_swift,
};

/// The fixture app's core crate, beside this one.
fn fixture_crate() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../flat_fixture")
}

/// A folder of its own below the target's temporary directory, empty.
fn fresh_folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

/// The phrases' part of the fixture's catalog (`flat_fixture/locales`):
/// the union `CorePhrase` its worded type crosses as.
fn phrases_part() -> Schema {
    let catalog = amboss_i18n_catalog::read_locales(&fixture_crate().join("locales"))
        .unwrap_or_else(|error| panic!("the fixture's catalog: {error}"));
    catalog
        .schema_part()
        .unwrap_or_else(|error| panic!("the fixture's phrases' part: {error}"))
}

/// The fixture's schema as its shells read it: the app's, the phrases'
/// part merged in.
fn shell_schema() -> Schema {
    app_schema(&fixture_crate())
        .unwrap_or_else(|error| panic!("{error}"))
        .merged(phrases_part())
        .expect("the parts agree")
}

/// The phrases' part and a part of the app's own beside it.
fn both_parts() -> Schema {
    phrases_part()
        .merged(greeting_part())
        .expect("the parts agree")
}

/// A part of the app's own, as the phrases' is: a table `Greeting { name }`.
fn greeting_part() -> Schema {
    Schema {
        types: vec![CrossingType {
            name: "Greeting".to_string(),
            origin: Origin::Helper,
            shape: Shape::Table(vec![Field {
                name: "name".to_string(),
                member: None,
                mapped: Mapped::Text(Text::String),
                flat: FlatType::String,
                slot: 0,
            }]),
        }],
        views: Vec::new(),
        shell_fns: Vec::new(),
        withheld: BTreeSet::new(),
    }
}

// Scenario: the codegen step reads the fixture's crate – the same scan, the
// same roots as the macro at the fixture's build: the `.fbs` it emits is the
// fixture's `FLAT_SCHEMA`, byte for byte.
#[test]
fn the_codegen_step_emits_the_fixtures_flat_schema() {
    let schema = app_schema(&fixture_crate()).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(emit_fbs(&schema.types), FLAT_SCHEMA);
}

// Scenario: a Flutter shell's files written for the fixture: the `.fbs` is
// `FLAT_SCHEMA` with the phrases' part its worded type needs, the typed
// layer the one `emit_dart` writes over the readers flatc writes beside it;
// with a part of the app's own besides, the `.fbs` holds the app's schema
// and both parts, and a second write changes no file.
#[test]
fn write_flutter_writes_the_fbs_and_the_typed_layer() {
    let folder = fresh_folder("codegen_write_flutter");
    let fbs = folder.join("schema/fixture.fbs");
    let dart = folder.join("lib/generated");
    let files = DartFiles {
        fbs: &fbs,
        dart: &dart,
    };

    let layer = write_flutter(&fixture_crate(), Some(phrases_part()), &files)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(layer, dart.join("fixture.dart"));
    let schema = shell_schema();
    assert_eq!(
        std::fs::read_to_string(&fbs).ok(),
        Some(emit_fbs(&schema.types))
    );
    let expected = emit_dart(&schema, &flatc_dart_file("fixture")).expect("the layer");
    assert_eq!(std::fs::read_to_string(&layer).ok(), Some(expected));

    write_flutter(&fixture_crate(), Some(both_parts()), &files)
        .unwrap_or_else(|error| panic!("{error}"));
    let merged = schema.merged(greeting_part()).expect("the parts agree");
    let written = std::fs::read_to_string(&fbs).expect("the .fbs");
    assert_eq!(written, emit_fbs(&merged.types));
    assert!(written.contains("table Greeting {"), "{written}");
    let modified = std::fs::metadata(&fbs)
        .and_then(|meta| meta.modified())
        .ok();
    write_flutter(&fixture_crate(), Some(both_parts()), &files)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        std::fs::metadata(&fbs)
            .and_then(|meta| meta.modified())
            .ok(),
        modified
    );
}

// Scenario: a Kotlin shell's files written for the fixture: the `.fbs` is
// `FLAT_SCHEMA` with the phrases' part its worded type needs, the typed
// layer the one `emit_kotlin` writes, in its package's folder; with a part
// of the app's own besides, the `.fbs` holds the app's schema and both
// parts, and a second write changes no file.
#[test]
fn write_kotlin_writes_the_fbs_and_the_typed_layer() {
    let folder = fresh_folder("codegen_write_kotlin");
    let fbs = folder.join("schema/fixture.fbs");
    let kotlin = folder.join("src/main/kotlin");
    let files = KotlinFiles {
        fbs: &fbs,
        kotlin: &kotlin,
        package: "fixture.amboss",
    };

    let layer = write_kotlin(&fixture_crate(), Some(phrases_part()), &files)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(layer, kotlin.join("fixture/amboss/fixture.kt"));
    let schema = shell_schema();
    assert_eq!(
        std::fs::read_to_string(&fbs).ok(),
        Some(emit_fbs(&schema.types))
    );
    let expected = emit_kotlin(&schema, "fixture.amboss").expect("the layer");
    assert_eq!(std::fs::read_to_string(&layer).ok(), Some(expected));

    write_kotlin(&fixture_crate(), Some(both_parts()), &files)
        .unwrap_or_else(|error| panic!("{error}"));
    let merged = schema.merged(greeting_part()).expect("the parts agree");
    let written = std::fs::read_to_string(&fbs).expect("the .fbs");
    assert_eq!(written, emit_fbs(&merged.types));
    let modified = std::fs::metadata(&layer)
        .and_then(|meta| meta.modified())
        .ok();
    write_kotlin(&fixture_crate(), Some(both_parts()), &files)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        std::fs::metadata(&layer)
            .and_then(|meta| meta.modified())
            .ok(),
        modified
    );
}

// Scenario: a Swift shell's files written for the fixture: the `.fbs` is
// `FLAT_SCHEMA` with the phrases' part its worded type needs, the typed
// layer the one `emit_swift` writes beside the code flatc writes into the
// same folder; with a part of the app's own besides, the `.fbs` holds the
// app's schema and both parts, and a second write changes no file.
#[test]
fn write_swift_writes_the_fbs_and_the_typed_layer() {
    let folder = fresh_folder("codegen_write_swift");
    let fbs = folder.join("schema/fixture.fbs");
    let swift = folder.join("Sources/Fixture");
    let files = SwiftFiles {
        fbs: &fbs,
        swift: &swift,
    };

    let layer = write_swift(&fixture_crate(), Some(phrases_part()), &files)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(layer, swift.join("fixture.swift"));
    let schema = shell_schema();
    assert_eq!(
        std::fs::read_to_string(&fbs).ok(),
        Some(emit_fbs(&schema.types))
    );
    let expected = emit_swift(&schema, &flatc_swift_file("fixture")).expect("the layer");
    assert_eq!(std::fs::read_to_string(&layer).ok(), Some(expected));

    write_swift(&fixture_crate(), Some(both_parts()), &files)
        .unwrap_or_else(|error| panic!("{error}"));
    let merged = schema.merged(greeting_part()).expect("the parts agree");
    let written = std::fs::read_to_string(&fbs).expect("the .fbs");
    assert_eq!(written, emit_fbs(&merged.types));
    let modified = std::fs::metadata(&layer)
        .and_then(|meta| meta.modified())
        .ok();
    write_swift(&fixture_crate(), Some(both_parts()), &files)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        std::fs::metadata(&layer)
            .and_then(|meta| meta.modified())
            .ok(),
        modified
    );
}

// Scenario: a Rust shell's file written for the fixture: its Rust typed
// layer with the phrases' part its worded type needs, read and written
// with the path the shell names; with a part of the app's own merged in
// besides, the layer holds its type too; written again unchanged, the file
// stays as it is. No `.fbs`: the layer reads with `amboss_core::flat`, no
// flatc.
#[test]
fn write_rust_writes_the_typed_layer() {
    let folder = fresh_folder("codegen_write_rust");
    let rust = folder.join("out/fixture_layer.rs");
    let files = RustFiles {
        rust: &rust,
        flat: "app_wiring::flat",
    };

    let layer = write_rust(&fixture_crate(), Some(phrases_part()), &files)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(layer, rust);
    let schema = shell_schema();
    let expected = emit_rust(&schema, "app_wiring::flat").expect("the layer");
    assert_eq!(std::fs::read_to_string(&layer).ok(), Some(expected));

    write_rust(&fixture_crate(), Some(both_parts()), &files)
        .unwrap_or_else(|error| panic!("{error}"));
    let merged = schema.merged(greeting_part()).expect("the parts agree");
    let written = std::fs::read_to_string(&layer).expect("the layer");
    assert_eq!(
        written,
        emit_rust(&merged, "app_wiring::flat").expect("the layer")
    );
    assert!(written.contains("pub struct Greeting {"), "{written}");
    let modified = std::fs::metadata(&layer)
        .and_then(|meta| meta.modified())
        .ok();
    write_rust(&fixture_crate(), Some(both_parts()), &files)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        std::fs::metadata(&layer)
            .and_then(|meta| meta.modified())
            .ok(),
        modified
    );
}

// Scenario: a directory that holds no app's core crate is refused as the
// macro refuses it: no domain model below it; nothing is written.
#[test]
fn a_crate_without_a_model_is_refused() {
    let folder = fresh_folder("codegen_no_model");
    let fbs = folder.join("schema/none.fbs");
    let files = DartFiles {
        fbs: &fbs,
        dart: &folder,
    };
    let Err(CodegenError::Read(messages)) =
        write_flutter(Path::new(env!("CARGO_MANIFEST_DIR")), None, &files)
    else {
        panic!("a crate without a model read");
    };
    assert!(
        messages
            .iter()
            .any(|message| message.contains("found no domain model")),
        "{messages:?}"
    );
    assert!(!fbs.exists());
}

// Scenario: the fixture words a type (`#[amboss::worded]`), which crosses as
// the union `CorePhrase` of the phrases' part: without that part no shell's
// files are written – the refusal names the type and the part.
#[test]
fn a_worded_type_without_the_phrases_part_is_refused() {
    let folder = fresh_folder("codegen_unphrased");
    let fbs = folder.join("schema/fixture.fbs");
    let files = DartFiles {
        fbs: &fbs,
        dart: &folder,
    };
    let Err(CodegenError::Schema(error)) = write_flutter(&fixture_crate(), None, &files) else {
        panic!("a worded type crossed without its phrases");
    };
    assert!(
        error
            .problems
            .iter()
            .any(|problem| problem.contains("`ShelfNotice`")
                && problem.contains("Catalog::schema_part")),
        "{error}"
    );
    assert!(!fbs.exists());
}
