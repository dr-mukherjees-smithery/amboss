//! The catalog's files: `locales/<tag>.core.ftl` and
//! `locales/<tag>.shell.ftl` read, each platform's files written – what an
//! app's `xtask` calls.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::android::{AndroidPackages, TypedAndroidPackages};
use crate::catalog::{Catalog, CatalogError, Reach};
use crate::flutter::{ArbError, TypedFlutterImports};

/// Why the translation files were not read, or a platform's not written.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{}: the file's name is no language tag", path.display())]
    NoLanguageTag { path: PathBuf },
    #[error(
        "{}: a translation file says whose texts it holds; rename it to `<tag>.shell.ftl` (the shell's texts) or `<tag>.core.ftl` (the core's)",
        path.display()
    )]
    NoReach { path: PathBuf },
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
/// language's tag and its texts' reach: `<tag>.core.ftl` holds the core's
/// texts, `<tag>.shell.ftl` the shell's.
///
/// # Errors
/// When the folder or a file cannot be read; when an `.ftl` file's name
/// does not say its reach (`<tag>.ftl`); and when the files are no
/// catalog ([`Catalog::parse`]).
pub fn read_locales(locales: &Path) -> Result<Catalog, FileError> {
    let mut files = Vec::new();
    for entry in fs::read_dir(locales).map_err(io_error(locales))? {
        let path = entry.map_err(io_error(locales))?.path();
        if path.extension().is_some_and(|extension| extension == "ftl") {
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .ok_or_else(|| FileError::NoLanguageTag { path: path.clone() })?;
            let (language, reach) = stem
                .rsplit_once('.')
                .and_then(|(language, reach)| Some((language.to_string(), Reach::named(reach)?)))
                .ok_or_else(|| FileError::NoReach { path: path.clone() })?;
            let source = fs::read_to_string(&path).map_err(io_error(&path))?;
            files.push((language, reach, source));
        }
    }
    let sources: Vec<(&str, Reach, &str)> = files
        .iter()
        .map(|(language, reach, source)| (language.as_str(), *reach, source.as_str()))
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
/// [`write_apple`] writes it, `CorePhrase+Text.swift` over the layer's
/// `CorePhrase` ([`Catalog::apple_typed_phrase_swift`]), for the layer's
/// module, and – for a catalog with shell texts – `ShellPhrase.swift`
/// ([`Catalog::apple_shell_text_swift`]). `ShellPhrase.swift` is this
/// function's alone: the one of a catalog whose shell texts left is
/// removed.
///
/// # Errors
/// When a file cannot be written or the left one not removed.
pub fn write_apple_typed(catalog: &Catalog, source: &str, folder: &Path) -> Result<(), FileError> {
    write(
        &folder.join("Localizable.xcstrings"),
        &catalog.apple_string_catalog(),
    )?;
    write(
        &folder.join("CorePhrase+Text.swift"),
        &catalog.apple_typed_phrase_swift(source),
    )?;
    write_or_remove(
        &folder.join("ShellPhrase.swift"),
        (!catalog.shell_texts().is_empty()).then(|| catalog.apple_shell_text_swift(source)),
    )
}

/// A Rust shell's file beside its Rust typed layer: `file`, the layer's
/// `CorePhrase` worded by the app's tables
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
/// writes them, `generated/<layer package>/PhraseText.kt` over the
/// layer's `CorePhrase` ([`Catalog::android_typed_phrase_kotlin`]), and –
/// for a catalog with shell texts – `ShellPhrase.kt` beside it
/// ([`Catalog::android_shell_text_kotlin`]). `ShellPhrase.kt` there is
/// this function's alone: the one of a catalog whose shell texts left is
/// removed.
///
/// # Errors
/// As [`write_android`], and when the left file cannot be removed.
pub fn write_android_typed(
    catalog: &Catalog,
    source: &str,
    folder: &Path,
    packages: &TypedAndroidPackages,
) -> Result<(), FileError> {
    write_android_resources(catalog, source, folder)?;
    let package: PathBuf = packages.layer.split('.').collect();
    let generated = folder.join("generated").join(package);
    write(
        &generated.join("PhraseText.kt"),
        &catalog.android_typed_phrase_kotlin(source, packages),
    )?;
    write_or_remove(
        &generated.join("ShellPhrase.kt"),
        (!catalog.shell_texts().is_empty())
            .then(|| catalog.android_shell_text_kotlin(source, packages)),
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

/// A Flutter shell's files in `folder` when it reads the app's schema
/// through its Dart typed layer: `l10n/app_<language>.arb` for every
/// language ([`Catalog::flutter_arbs`]) and `phrase_text.dart` over the
/// layer's `CorePhrase` ([`Catalog::flutter_typed_phrase_dart`]). The
/// `app_*.arb` files of `folder/l10n` are this function's alone: one of a
/// language that left `locales/` is removed.
///
/// # Errors
/// When a text cannot be told in an `.arb` file ([`Catalog::flutter_arb`]),
/// a file cannot be written or a left one not removed.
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

/// Writes `content` as [`write`] does; without one the file is removed
/// where it is there, so a build compiles no type of texts that left.
fn write_or_remove(path: &Path, content: Option<String>) -> Result<(), FileError> {
    match content {
        Some(content) => write(path, &content),
        None if path.exists() => fs::remove_file(path).map_err(io_error(path)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::{FileError, read_locales, write_android_typed, write_apple_typed};
    use crate::test_catalog::{shell_texts, three_messages, two_kinds};
    use crate::{Catalog, CatalogError, Reach, TypedAndroidPackages};

    /// A folder of its own under the system's temporary one.
    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "amboss_i18n_catalog-files-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// The ids of `messages`.
    fn ids<'c>(messages: &[&'c crate::Message]) -> Vec<&'c str> {
        messages.iter().map(|message| message.id()).collect()
    }

    // Scenario: a folder with English's and German's two files each, and a
    // file that is no Fluent one. The texts of the `.core.ftl` files are
    // phrases, those of the `.shell.ftl` files shell texts, each German
    // one its English text's wording; the other file is not read.
    #[test]
    fn the_file_says_whose_texts_it_holds() {
        let folder = folder("two_files");
        fs::write(folder.join("en.core.ftl"), "saved = Saved\n").unwrap();
        fs::write(folder.join("en.shell.ftl"), "tab-home = Home\n").unwrap();
        fs::write(folder.join("de.core.ftl"), "saved = Gesichert\n").unwrap();
        fs::write(folder.join("de.shell.ftl"), "tab-home = Start\n").unwrap();
        fs::write(folder.join("notes.txt"), "no text").unwrap();
        let catalog = read_locales(&folder).unwrap();
        assert_eq!(ids(&catalog.phrases()), ["saved"]);
        assert_eq!(ids(&catalog.shell_texts()), ["tab-home"]);
        assert_eq!(catalog.languages(), &["de".to_string()]);
        assert_eq!(catalog.missing(), Vec::<(&str, Reach, &str)>::new());
        fs::remove_dir_all(&folder).unwrap();
    }

    // Scenario: a folder whose English is a plain `en.ftl`, then one with
    // a file of a reach there is none of (`en.texts.ftl`) beside the
    // shell's. Both are refused naming the file and the two names it may
    // take: a file's name says whose texts it holds, one way only.
    #[test]
    fn a_file_whose_name_says_no_reach_is_refused() {
        let folder = folder("plain");
        fs::write(folder.join("en.ftl"), "saved = Saved\n").unwrap();
        let refused = read_locales(&folder).unwrap_err();
        assert!(
            matches!(&refused, FileError::NoReach { path } if path == &folder.join("en.ftl")),
            "{refused}"
        );
        let told = refused.to_string();
        assert!(told.contains("en.ftl"), "{told}");
        assert!(told.contains("`<tag>.shell.ftl`"), "{told}");
        assert!(told.contains("`<tag>.core.ftl`"), "{told}");
        fs::remove_file(folder.join("en.ftl")).unwrap();
        fs::write(folder.join("en.shell.ftl"), "tab-home = Home\n").unwrap();
        fs::write(folder.join("en.texts.ftl"), "saved = Saved\n").unwrap();
        let refused = read_locales(&folder).unwrap_err();
        assert!(
            matches!(&refused, FileError::NoReach { path } if path == &folder.join("en.texts.ftl")),
            "{refused}"
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    // Scenario: a folder with the core's English file alone. Refused: the
    // shell's English file is the one every app has.
    #[test]
    fn a_folder_without_the_shells_english_file_is_refused() {
        let folder = folder("core_alone");
        fs::write(folder.join("en.core.ftl"), "saved = Saved\n").unwrap();
        let refused = read_locales(&folder).unwrap_err();
        assert!(
            matches!(refused, FileError::Catalog(CatalogError::NoEnglish)),
            "{refused}"
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    // Scenario: a Swift shell's typed files written for a catalog with
    // shell texts, then for one without. The first writes
    // `ShellPhrase.swift` – what `apple_shell_text_swift` gives – beside
    // the string catalog and `CorePhrase+Text.swift`; the second removes
    // it and keeps the other two.
    #[test]
    fn the_apple_shell_text_file_is_there_with_shell_texts_only() {
        let folder = folder("apple");
        let catalog = two_kinds();
        write_apple_typed(&catalog, "i18n/locales", &folder).unwrap();
        assert_eq!(
            fs::read_to_string(folder.join("ShellPhrase.swift")).unwrap(),
            catalog.apple_shell_text_swift("i18n/locales")
        );
        assert_eq!(
            fs::read_to_string(folder.join("CorePhrase+Text.swift")).unwrap(),
            catalog.apple_typed_phrase_swift("i18n/locales")
        );
        write_apple_typed(&three_messages(), "i18n/locales", &folder).unwrap();
        assert!(!folder.join("ShellPhrase.swift").exists());
        assert!(folder.join("CorePhrase+Text.swift").exists());
        assert!(folder.join("Localizable.xcstrings").exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    // Scenario: an Android shell's typed files likewise: `ShellPhrase.kt`
    // beside `PhraseText.kt` in the layer's package's folder for a catalog
    // with shell texts, removed for one without – a file never written
    // is not missed.
    #[test]
    fn the_android_shell_text_file_is_there_with_shell_texts_only() {
        let folder = folder("android");
        let packages = TypedAndroidPackages {
            layer: "app.example.amboss",
            resources: "app.example",
        };
        let generated = folder.join("generated/app/example/amboss");
        let empty: Catalog = shell_texts("");
        write_android_typed(&empty, "i18n/locales", &folder, &packages).unwrap();
        assert!(!generated.join("ShellPhrase.kt").exists());
        let catalog = two_kinds();
        write_android_typed(&catalog, "i18n/locales", &folder, &packages).unwrap();
        assert_eq!(
            fs::read_to_string(generated.join("ShellPhrase.kt")).unwrap(),
            catalog.android_shell_text_kotlin("i18n/locales", &packages)
        );
        assert_eq!(
            fs::read_to_string(generated.join("PhraseText.kt")).unwrap(),
            catalog.android_typed_phrase_kotlin("i18n/locales", &packages)
        );
        write_android_typed(&three_messages(), "i18n/locales", &folder, &packages).unwrap();
        assert!(!generated.join("ShellPhrase.kt").exists());
        assert!(generated.join("PhraseText.kt").exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
