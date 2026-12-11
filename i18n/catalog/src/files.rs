//! The catalog's files: `locales/*.ftl` read, each platform's files
//! written – what an app's `xtask` calls.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::android::{AndroidPackages, TypedAndroidPackages};
use crate::catalog::{Catalog, CatalogError};
use crate::flutter::{ArbError, FlutterImports, TypedFlutterImports};

/// Why the translation files were not read, or a platform's not written.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{}: the file's name is no language tag", path.display())]
    NoLanguageTag { path: PathBuf },
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error(transparent)]
    Arb(#[from] ArbError),
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> FileError {
    |source| FileError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The catalog of the `.ftl` files in `locales`, each named by its
/// language's tag.
///
/// # Errors
/// When the folder or a file cannot be read, and when the files are no
/// catalog ([`Catalog::parse`]).
pub fn read_locales(locales: &Path) -> Result<Catalog, FileError> {
    let mut files = Vec::new();
    for entry in fs::read_dir(locales).map_err(io_error(locales))? {
        let path = entry.map_err(io_error(locales))?.path();
        if path.extension().is_some_and(|extension| extension == "ftl") {
            let language = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .ok_or_else(|| FileError::NoLanguageTag { path: path.clone() })?
                .to_string();
            let source = fs::read_to_string(&path).map_err(io_error(&path))?;
            files.push((language, source));
        }
    }
    let sources: Vec<(&str, &str)> = files
        .iter()
        .map(|(language, source)| (language.as_str(), source.as_str()))
        .collect();
    Ok(Catalog::parse(&sources)?)
}

/// The Swift shell's files in `folder`: `Localizable.xcstrings` and
/// `Phrase+Text.swift`. `source` is how the generated files' headers name
/// the translation files.
///
/// # Errors
/// When a file cannot be written.
pub fn write_apple(catalog: &Catalog, source: &str, folder: &Path) -> Result<(), FileError> {
    write(
        &folder.join("Localizable.xcstrings"),
        &catalog.apple_string_catalog(),
    )?;
    write(
        &folder.join("Phrase+Text.swift"),
        &catalog.apple_phrase_swift(source),
    )
}

/// A Swift shell's files in `folder` when it reads the app's schema
/// through its Swift typed layer: `Localizable.xcstrings` as
/// [`write_apple`] writes it, and `TextPhrase+Text.swift` over the layer's
/// `TextPhrase` ([`Catalog::apple_typed_phrase_swift`]), for the layer's
/// module.
///
/// # Errors
/// When a file cannot be written.
pub fn write_apple_typed(catalog: &Catalog, source: &str, folder: &Path) -> Result<(), FileError> {
    write(
        &folder.join("Localizable.xcstrings"),
        &catalog.apple_string_catalog(),
    )?;
    write(
        &folder.join("TextPhrase+Text.swift"),
        &catalog.apple_typed_phrase_swift(source),
    )
}

/// A Rust shell's file beside its Rust typed layer: `file`, the layer's
/// `TextPhrase` worded by the app's tables
/// ([`Catalog::rust_typed_phrase`]), the app's `Phrase`, `Language` and
/// `text` found at `phrases`. A Rust shell words with the app's tables, so
/// no other file is written.
///
/// # Errors
/// When the file cannot be written.
pub fn write_rust_typed(
    catalog: &Catalog,
    source: &str,
    file: &Path,
    phrases: &str,
) -> Result<(), FileError> {
    write(file, &catalog.rust_typed_phrase(source, phrases))
}

/// The Android shell's files in `folder`: `res/values*/strings.xml`,
/// `res/xml/locales_config.xml` and `generated/<bindings package>/PhraseText.kt`.
/// `folder/res` is this function's alone: it is removed first.
///
/// # Errors
/// When a file cannot be written or `res` not removed.
pub fn write_android(
    catalog: &Catalog,
    source: &str,
    folder: &Path,
    packages: &AndroidPackages,
) -> Result<(), FileError> {
    write_android_resources(catalog, source, folder)?;
    let package: PathBuf = packages.bindings.split('.').collect();
    write(
        &folder.join("generated").join(package).join("PhraseText.kt"),
        &catalog.android_phrase_kotlin(source, packages),
    )
}

/// An Android shell's files in `folder` when it reads the app's schema
/// through its Kotlin typed layer: the resources as [`write_android`]
/// writes them, and `generated/<layer package>/PhraseText.kt` over the
/// layer's `TextPhrase` ([`Catalog::android_typed_phrase_kotlin`]).
///
/// # Errors
/// As [`write_android`].
pub fn write_android_typed(
    catalog: &Catalog,
    source: &str,
    folder: &Path,
    packages: &TypedAndroidPackages,
) -> Result<(), FileError> {
    write_android_resources(catalog, source, folder)?;
    let package: PathBuf = packages.layer.split('.').collect();
    write(
        &folder.join("generated").join(package).join("PhraseText.kt"),
        &catalog.android_typed_phrase_kotlin(source, packages),
    )
}

/// `folder/res`: a `strings.xml` per language and the locale list, `res`
/// removed first.
fn write_android_resources(
    catalog: &Catalog,
    source: &str,
    folder: &Path,
) -> Result<(), FileError> {
    // A language that left `locales/` must leave the resources too.
    let resources = folder.join("res");
    if resources.exists() {
        fs::remove_dir_all(&resources).map_err(io_error(&resources))?;
    }
    for language in catalog.all_languages() {
        write(
            &resources
                .join(Catalog::android_values_folder(language))
                .join("strings.xml"),
            &catalog.android_strings(source, language),
        )?;
    }
    write(
        &resources.join("xml/locales_config.xml"),
        &catalog.android_locales_config(source),
    )
}

/// A Flutter shell's files in `folder`: `l10n/app_<language>.arb` for
/// every language ([`Catalog::flutter_arbs`]) and `phrase_text.dart`
/// ([`Catalog::flutter_phrase_dart`]). The `app_*.arb` files of
/// `folder/l10n` are this function's alone: one of a language that left
/// `locales/` is removed.
///
/// # Errors
/// When a text cannot be told in an `.arb` file ([`Catalog::flutter_arb`]),
/// a file cannot be written or a left one not removed.
pub fn write_flutter(
    catalog: &Catalog,
    source: &str,
    folder: &Path,
    imports: &FlutterImports,
) -> Result<(), FileError> {
    write_arbs(catalog, folder)?;
    write(
        &folder.join("phrase_text.dart"),
        &catalog.flutter_phrase_dart(source, imports),
    )
}

/// A Flutter shell's files in `folder` when it reads the app's schema
/// through its Dart typed layer: the `.arb` files as [`write_flutter`]
/// writes them, and `phrase_text.dart` over the layer's `TextPhrase`
/// ([`Catalog::flutter_typed_phrase_dart`]).
///
/// # Errors
/// As [`write_flutter`].
pub fn write_flutter_typed(
    catalog: &Catalog,
    source: &str,
    folder: &Path,
    imports: &TypedFlutterImports,
) -> Result<(), FileError> {
    write_arbs(catalog, folder)?;
    write(
        &folder.join("phrase_text.dart"),
        &catalog.flutter_typed_phrase_dart(source, imports),
    )
}

/// `folder/l10n/app_<language>.arb` for every language, a left one
/// removed.
fn write_arbs(catalog: &Catalog, folder: &Path) -> Result<(), FileError> {
    let arbs = folder.join("l10n");
    let files = catalog.flutter_arbs()?;
    for (name, content) in &files {
        write(&arbs.join(name), content)?;
    }
    for entry in fs::read_dir(&arbs).map_err(io_error(&arbs))? {
        let path = entry.map_err(io_error(&arbs))?.path();
        let left = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.starts_with("app_")
                    && name.ends_with(".arb")
                    && !files.iter().any(|(written, _)| written == name)
            });
        if left {
            fs::remove_file(&path).map_err(io_error(&path))?;
        }
    }
    Ok(())
}

/// Writes the file unless it holds `content` already, so an unchanged
/// catalog leaves the build tools' timestamps alone.
pub(crate) fn write(path: &Path, content: &str) -> Result<(), FileError> {
    if fs::read_to_string(path).is_ok_and(|existing| existing == content) {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(io_error(folder))?;
    }
    fs::write(path, content).map_err(io_error(path))
}
