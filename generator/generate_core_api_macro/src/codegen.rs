//! The app's codegen step: what the shells read of an app, written as
//! files – the schema's `.fbs` and the Dart or the Swift typed layer over
//! the code `flatc --dart` / `--swift` writes from it, the Kotlin typed
//! layer, or the Rust one; these two need no `flatc`. An app's `xtask`
//! calls it, a Rust shell's `build.rs` ([`build_rust`]); it needs no
//! proc-macro context.
//!
//! It reads the app's core crate as `generate_core_api` reads it at the
//! crate's build – the same scan, the same roots, `amboss_schema`'s
//! mapping –, so the shells' readers and the generated Rust writers and
//! readers agree: the `.fbs` is the crate's `FLAT_SCHEMA`, and the parts
//! an app adds of its own (the phrases', `amboss_i18n_catalog`'s
//! `Catalog::schema_part`).

use std::fmt;
use std::path::{Path, PathBuf};

pub use amboss_schema::{
    DartFiles, KotlinFiles, RustFiles, Schema, SchemaError, SwiftFiles, WriteError,
};
use generate_sql_schema_macro::TypeRegistry;

use crate::generate_core_api_macro_impl::{flat_input, processing_error, scan_app};
use crate::parsing::basic_parsing::parse_models;
use crate::parsing::parse_views::parse_views_of;
use crate::shell_open::open_message_of;

/// Why the codegen step wrote nothing.
#[derive(Debug)]
pub enum CodegenError {
    /// The crate cannot be read as `generate_core_api` reads it – its build
    /// fails the same way: every message.
    Read(Vec<String>),
    /// What crosses cannot be mapped, or the app's schema and its own part
    /// disagree.
    Schema(SchemaError),
    Write(WriteError),
}

impl CodegenError {
    fn read(error: syn::Error) -> Self {
        CodegenError::Read(error.into_iter().map(|error| error.to_string()).collect())
    }
}

impl fmt::Display for CodegenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodegenError::Read(messages) => write!(
                f,
                "the app's core crate cannot be read as generate_core_api reads it: {}",
                messages.join("; ")
            ),
            CodegenError::Schema(error) => error.fmt(f),
            CodegenError::Write(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for CodegenError {}

/// The schema of the app whose core crate – the one invoking
/// `generate_core_api` – lies in `crate_dir`: what the macro maps there,
/// whose `.fbs` ([`amboss_schema::emit_fbs`]) is the crate's `FLAT_SCHEMA`.
///
/// # Errors
/// What fails the crate's build too: a crate the macro cannot read (no
/// model, two of one name, a file that does not parse) or a type that
/// crosses but cannot be mapped.
pub fn app_schema(crate_dir: &Path) -> Result<Schema, CodegenError> {
    let app = scan_app(crate_dir, None).map_err(CodegenError::read)?;
    let models = parse_models(&app.domains).map_err(CodegenError::read)?;
    // The invoking crate's name shapes only the views' `use` statements,
    // not what they take and return.
    let views = parse_views_of(
        app.files.iter().map(|file| (&file.base_path, &file.ast)),
        None,
    )
    .map_err(CodegenError::read)?
    .views;
    let error = processing_error(&models);
    let model_names: Vec<String> = models.iter().map(|model| model.ident.to_string()).collect();
    let registry = TypeRegistry::scanned(&app.files, &app.contracts, &model_names)
        .map_err(CodegenError::read)?;
    let mut flat = flat_input(
        &registry,
        &app.domains,
        &models,
        &views,
        &error.wrapper,
        &model_names,
    );
    flat.roots.open = open_message_of(&app.files).map_err(CodegenError::read)?;
    flat.roots.shell_fns = crate::shell_fn::schema_roots_of(&app.files);
    flat.roots.answer = Some(amboss_schema::AnswerRoot {
        constants: crate::shell_start::constants_root_of(&app.files),
    });
    flat.schema().map_err(CodegenError::Schema)
}

/// A Flutter shell's files of the app whose core crate lies in
/// `crate_dir`: the schema – the app's ([`app_schema`]) and `part`, the
/// app's own part, the phrases' – as `files.fbs`, and its Dart typed layer
/// in `files.dart`, each written only when it changed
/// ([`amboss_schema::write_dart`]). `flatc --dart -o <files.dart>
/// <files.fbs>` writes the readers the layer imports. Returns the typed
/// layer's path.
///
/// # Errors
/// What [`app_schema`] refuses, a part that disagrees with the app's
/// schema ([`Schema::merged`]), a worded type without the phrases' part
/// ([`Schema::phrased`]), what [`amboss_schema::write_dart`] refuses.
pub fn write_flutter(
    crate_dir: &Path,
    part: Option<Schema>,
    files: &DartFiles<'_>,
) -> Result<PathBuf, CodegenError> {
    let schema = shell_schema(crate_dir, part)?;
    amboss_schema::write_dart(&schema, files).map_err(CodegenError::Write)
}

/// A Kotlin shell's files of the app whose core crate lies in
/// `crate_dir`: the schema – the app's ([`app_schema`]) and `part`, the
/// app's own part, the phrases' – as `files.fbs`, and its Kotlin typed
/// layer in the package `files.package` under `files.kotlin`, each written
/// only when it changed ([`amboss_schema::write_kotlin`]). No `flatc`: the
/// layer reads the bytes itself and writes them with `flatbuffers-java`'s
/// builder. Returns the typed layer's path.
///
/// # Errors
/// What [`app_schema`] refuses, a part that disagrees with the app's
/// schema ([`Schema::merged`]), a worded type without the phrases' part
/// ([`Schema::phrased`]), what [`amboss_schema::write_kotlin`]
/// refuses.
pub fn write_kotlin(
    crate_dir: &Path,
    part: Option<Schema>,
    files: &KotlinFiles<'_>,
) -> Result<PathBuf, CodegenError> {
    let schema = shell_schema(crate_dir, part)?;
    amboss_schema::write_kotlin(&schema, files).map_err(CodegenError::Write)
}

/// A Swift shell's files of the app whose core crate lies in `crate_dir`:
/// the schema – the app's ([`app_schema`]) and `part`, the app's own part,
/// the phrases' – as `files.fbs`, and its Swift typed layer in
/// `files.swift`, each written only when it changed
/// ([`amboss_schema::write_swift`]). `flatc --swift -o <files.swift>
/// <files.fbs>` writes the code the layer calls, into the same module.
/// Returns the typed layer's path.
///
/// # Errors
/// What [`app_schema`] refuses, a part that disagrees with the app's
/// schema ([`Schema::merged`]), a worded type without the phrases' part
/// ([`Schema::phrased`]), what [`amboss_schema::write_swift`]
/// refuses.
pub fn write_swift(
    crate_dir: &Path,
    part: Option<Schema>,
    files: &SwiftFiles<'_>,
) -> Result<PathBuf, CodegenError> {
    let schema = shell_schema(crate_dir, part)?;
    amboss_schema::write_swift(&schema, files).map_err(CodegenError::Write)
}

/// A Rust shell's typed layer of the app whose core crate lies in
/// `crate_dir`: of the schema – the app's ([`app_schema`]) and `part`, the
/// app's own part, the phrases' –, in the file `files.rust`, reading and
/// writing with the module at the path `files.flat` (an app's
/// `app_wiring::flat`); written only when it changed
/// ([`amboss_schema::write_rust`]). No `flatc` and no `.fbs`: the layer
/// reads with Amboss's checked reader. Returns the layer's path.
///
/// # Errors
/// What [`app_schema`] refuses, a part that disagrees with the app's
/// schema ([`Schema::merged`]), a worded type without the phrases' part
/// ([`Schema::phrased`]), what [`amboss_schema::write_rust`]
/// refuses.
pub fn write_rust(
    crate_dir: &Path,
    part: Option<Schema>,
    files: &RustFiles<'_>,
) -> Result<PathBuf, CodegenError> {
    let schema = shell_schema(crate_dir, part)?;
    amboss_schema::write_rust(&schema, files).map_err(CodegenError::Write)
}

/// [`write_rust`] from a Rust shell's `build.rs`: cargo runs the build
/// again when a file below `crate_dir` changes – the scan reads every
/// `.rs` there –, and the layer is written, into `OUT_DIR` as a rule, for
/// the shell to `include!`. A part of the app's own names its files to
/// cargo itself (the phrases' `locales/`).
///
/// # Errors
/// As [`write_rust`].
pub fn build_rust(
    crate_dir: &Path,
    part: Option<Schema>,
    files: &RustFiles<'_>,
) -> Result<PathBuf, CodegenError> {
    println!("cargo::rerun-if-changed={}", crate_dir.display());
    write_rust(crate_dir, part, files)
}

/// The app's schema with the part of its own merged in; a worded type
/// (`#[amboss::worded]`) needs the phrases' part, which defines the union
/// it crosses as ([`Schema::phrased`]).
fn shell_schema(crate_dir: &Path, part: Option<Schema>) -> Result<Schema, CodegenError> {
    let schema = app_schema(crate_dir)?;
    let schema = match part {
        Some(part) => schema.merged(part).map_err(CodegenError::Schema)?,
        None => schema,
    };
    schema.phrased().map_err(CodegenError::Schema)
}
