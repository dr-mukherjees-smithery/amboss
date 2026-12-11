//! The fixture's Rust typed layer, written by the app's codegen step as a
//! Rust shell's build writes it (`fixture_layer.rs`, no tool needed), with
//! the phrases' part of its catalog (`flat_fixture/locales`) merged in – the
//! union `TextPhrase` its worded type crosses as, and the layer's
//! `TextPhrase` worded (`text_phrase.rs`); the phrases the catalog
//! generates (`phrases.rs`), which the tests' phrasing words it with, as an
//! app's bridge does; the fixture's schema – the `.fbs` the generator
//! emitted for it (`FLAT_SCHEMA`) and the phrases' part – written to
//! `OUT_DIR`, and `flatc`'s Rust readers of it beside it
//! (`fixture_generated.rs`). Without `flatc` 25.9.23 on the path (the dev
//! shell has it) the tests against those readers are left out
//! (`cfg(flatc_missing)`), with a warning.

use std::path::{Path, PathBuf};
use std::process::Command;

use generate_core_api_macro::codegen::{RustFiles, app_schema, build_rust};

/// The `flatc` the shells' readers are written by – and `flatbuffers`'
/// version in `Cargo.toml`.
const FLATC_VERSION: &str = "flatc version 25.9.23";

fn main() {
    println!("cargo::rustc-check-cfg=cfg(flatc_missing)");
    println!("cargo::rerun-if-env-changed=PATH");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let fixture = Path::new(&manifest).join("../flat_fixture");
    let locales = fixture.join("locales");
    println!("cargo::rerun-if-changed={}", locales.display());
    let catalog = amboss_i18n_catalog::read_locales(&locales)
        .unwrap_or_else(|error| panic!("the fixture's catalog: {error}"));
    let part = catalog
        .schema_part()
        .unwrap_or_else(|error| panic!("the fixture's phrases' part: {error}"));
    std::fs::write(out.join("phrases.rs"), catalog.rust_tables())
        .expect("the fixture's phrases are written to OUT_DIR");
    std::fs::write(
        out.join("text_phrase.rs"),
        catalog.rust_typed_phrase("flat_fixture/locales", "crate::phrasing::phrases"),
    )
    .expect("the Rust typed layer's phrase worded is written to OUT_DIR");
    build_rust(
        &fixture,
        Some(part.clone()),
        &RustFiles {
            rust: &out.join("fixture_layer.rs"),
            flat: "amboss_core::flat",
        },
    )
    .unwrap_or_else(|error| panic!("the fixture's Rust typed layer: {error}"));
    let merged = app_schema(&fixture)
        .and_then(|schema| {
            schema
                .merged(part)
                .map_err(generate_core_api_macro::codegen::CodegenError::Schema)
        })
        .unwrap_or_else(|error| panic!("the fixture's schema with its phrases: {error}"));
    let schema = out.join("fixture.fbs");
    std::fs::write(&schema, amboss_schema::emit_fbs(&merged.types))
        .expect("the fixture's schema is written to OUT_DIR");
    let version = Command::new("flatc").arg("--version").output();
    let found = version
        .as_ref()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).trim() == FLATC_VERSION);
    if !found {
        println!(
            "cargo::warning=`{FLATC_VERSION}` is not on the path (the dev shell has it): \
             the tests against flatc's readers are skipped"
        );
        println!("cargo::rustc-cfg=flatc_missing");
        return;
    }
    let status = Command::new("flatc")
        .arg("--rust")
        .arg("-o")
        .arg(&out)
        .arg(&schema)
        .status()
        .expect("flatc runs");
    assert!(
        status.success(),
        "flatc refused the fixture's schema: {}",
        schema.display()
    );
}
