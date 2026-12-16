//! An app's `build.rs` in one call: the `.ftl` files of `locales/` as the
//! Rust its crate includes.

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::catalog::{Catalog, Reach};
use crate::files::{FileError, read_locales, write};
use crate::schema::MOST_PHRASES;

/// Why the build script did not write the phrases.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error(transparent)]
    File(#[from] FileError),
    #[error("OUT_DIR is not set: this runs in a build script")]
    NoOutDir,
    #[error(
        "I18N_STRICT=1: every language must hold every English text\n{}",
        lacking.join("\n")
    )]
    Untranslated { lacking: Vec<String> },
    #[error(
        "the catalog holds {count} texts as phrases; a phrase crosses to the shells as a \
         FlatBuffers union of at most {most} – a text a shell names itself is no phrase in \
         en.shell.ftl"
    )]
    TooManyTexts { count: usize, most: usize },
}

/// The whole of an app's `build.rs`: turns the `.ftl` files of `locales`
/// (relative to the crate) into `$OUT_DIR/phrases.rs`, which the crate
/// includes with `amboss_i18n::include_phrases!()`.
///
/// Files that are no catalog fail the build – a phrase without English
/// cannot exist –, and so do more than [`MOST_PHRASES`] phrases: the
/// generated `Phrase` writes itself as a FlatBuffers union, whose type tag
/// is one byte. A shell text – one of `<tag>.shell.ftl` – is no variant of
/// `Phrase` and is not limited; it is checked as a phrase is. A text a
/// language lacks is a warning (English shows instead); with
/// `I18N_STRICT=1`, set for a store build, it fails the build too, told
/// by the file that lacks it.
pub fn build_phrases(locales: impl AsRef<Path>) -> ExitCode {
    let locales = locales.as_ref();
    println!("cargo:rerun-if-changed={}", locales.display());
    println!("cargo:rerun-if-env-changed=I18N_STRICT");
    let strict = env::var("I18N_STRICT").is_ok_and(|value| value == "1");
    let written = env::var_os("OUT_DIR")
        .ok_or(BuildError::NoOutDir)
        .and_then(|out| write_phrases(locales, &PathBuf::from(out).join("phrases.rs"), strict));
    match written {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(untranslated)) => {
            let package = env::var("CARGO_PKG_NAME").unwrap_or_default();
            println!(
                "cargo:warning=i18n: {untranslated}; `cargo test -p {package}` lists them, I18N_STRICT=1 refuses them"
            );
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("i18n: {reason}");
            ExitCode::FAILURE
        }
    }
}

/// Writes the catalog's Rust to `out`. `Some` says how many texts are
/// not translated, in which languages.
fn write_phrases(locales: &Path, out: &Path, strict: bool) -> Result<Option<String>, BuildError> {
    let catalog = read_locales(locales)?;
    let phrases = catalog.phrases().len();
    if phrases > MOST_PHRASES {
        return Err(BuildError::TooManyTexts {
            count: phrases,
            most: MOST_PHRASES,
        });
    }
    if strict && !catalog.missing().is_empty() {
        return Err(BuildError::Untranslated {
            lacking: missing_by_file(&catalog)
                .iter()
                .map(|((language, reach), ids)| {
                    format!("{language}.{reach}.ftl lacks {}", ids.join(", "))
                })
                .collect(),
        });
    }
    let missing = missing_by_language(&catalog);
    write(out, &catalog.rust_tables())?;
    if missing.is_empty() {
        return Ok(None);
    }
    let total: usize = missing.values().map(Vec::len).sum();
    let languages: Vec<String> = missing
        .iter()
        .take(4)
        .map(|(language, ids)| format!("{language}: {}", ids.len()))
        .collect();
    let more = if missing.len() > languages.len() {
        ", …"
    } else {
        ""
    };
    Ok(Some(format!(
        "{total} texts are not translated and show in English ({}{more})",
        languages.join(", ")
    )))
}

fn missing_by_language(catalog: &Catalog) -> BTreeMap<&str, Vec<&str>> {
    let mut missing: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (language, _, id) in catalog.missing() {
        missing.entry(language).or_default().push(id);
    }
    missing
}

/// The texts each file of a language lacks – one that is not there lacks
/// every text of its reach.
fn missing_by_file(catalog: &Catalog) -> BTreeMap<(&str, Reach), Vec<&str>> {
    let mut missing: BTreeMap<(&str, Reach), Vec<&str>> = BTreeMap::new();
    for (language, reach, id) in catalog.missing() {
        missing.entry((language, reach)).or_default().push(id);
    }
    missing
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::{BuildError, write_phrases};

    /// A folder of its own under the system's temporary one, with the
    /// core's English file of two texts and German one of the first, and
    /// the shell's English file without a text.
    fn locales(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("amboss_i18n_catalog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("locales")).unwrap();
        fs::write(
            folder.join("locales/en.core.ftl"),
            "cancel = Cancel\ndone = Done\n",
        )
        .unwrap();
        fs::write(folder.join("locales/en.shell.ftl"), "").unwrap();
        fs::write(folder.join("locales/de.core.ftl"), "cancel = Abbrechen\n").unwrap();
        folder
    }

    // Scenario: German lacks a text. The phrases are written all the same
    // – German shows the English –, and the build is told what to warn of.
    #[test]
    fn a_missing_translation_is_a_warning() {
        let folder = locales("warning");
        let out = folder.join("out/phrases.rs");
        let untranslated = write_phrases(&folder.join("locales"), &out, false).unwrap();
        assert_eq!(
            untranslated.as_deref(),
            Some("1 texts are not translated and show in English (de: 1)")
        );
        assert!(
            fs::read_to_string(&out)
                .unwrap()
                .contains("pub enum Phrase")
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    // Scenario: the same files in a strict build (`I18N_STRICT=1`): the
    // build fails naming the file and the text, and writes nothing.
    #[test]
    fn a_strict_build_refuses_a_missing_translation() {
        let folder = locales("strict");
        let out = folder.join("out/phrases.rs");
        let refused = write_phrases(&folder.join("locales"), &out, true).unwrap_err();
        assert!(
            matches!(&refused, BuildError::Untranslated { lacking } if lacking == &["de.core.ftl lacks done"]),
            "{refused}"
        );
        assert!(!out.exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    // Scenario: 255 phrases in the core's files and two shell texts in the
    // shell's, the second one German lacks. The shell texts do not count
    // against the union: the phrases are written, without a shell text
    // among them. A shell text is checked as a phrase is: the missing one
    // is warned of, and refused by a strict build naming the shell's
    // German file.
    #[test]
    fn shell_texts_are_checked_and_not_counted() {
        let folder = locales("shell");
        let phrases: String = (0..255)
            .map(|n| format!("text-n{n} = Text {n}\n"))
            .collect();
        let english = "tab-home = Home\ntab-photos = Photos\n";
        fs::write(folder.join("locales/en.core.ftl"), &phrases).unwrap();
        fs::write(folder.join("locales/en.shell.ftl"), english).unwrap();
        fs::write(folder.join("locales/de.core.ftl"), &phrases).unwrap();
        fs::write(folder.join("locales/de.shell.ftl"), "tab-home = Start\n").unwrap();
        let out = folder.join("out/phrases.rs");
        let refused = write_phrases(&folder.join("locales"), &out, true).unwrap_err();
        assert!(
            matches!(&refused, BuildError::Untranslated { lacking } if lacking == &["de.shell.ftl lacks tab-photos"]),
            "{refused}"
        );
        let untranslated = write_phrases(&folder.join("locales"), &out, false).unwrap();
        assert_eq!(
            untranslated.as_deref(),
            Some("1 texts are not translated and show in English (de: 1)")
        );
        let written = fs::read_to_string(&out).unwrap();
        assert!(written.contains("    TextN254,\n"), "{written}");
        assert!(!written.contains("TabHome"), "{written}");
        fs::remove_dir_all(&folder).unwrap();
    }

    // Scenario: a language with one of its two files only – German with
    // the core's, French with the shell's –, each complete. A strict build
    // tells each file that is not there with every text of its reach.
    #[test]
    fn a_file_that_is_not_there_lacks_every_text_of_its_reach() {
        let folder = locales("one_file");
        let locales = folder.join("locales");
        fs::write(
            locales.join("en.shell.ftl"),
            "tab-home = Home\nback = Back\n",
        )
        .unwrap();
        fs::write(
            locales.join("de.core.ftl"),
            "cancel = Abbrechen\ndone = Fertig\n",
        )
        .unwrap();
        fs::write(
            locales.join("fr.shell.ftl"),
            "tab-home = Accueil\nback = Retour\n",
        )
        .unwrap();
        let out = folder.join("out/phrases.rs");
        let refused = write_phrases(&locales, &out, true).unwrap_err();
        assert!(
            matches!(&refused, BuildError::Untranslated { lacking } if lacking == &[
                "de.shell.ftl lacks tab-home, back",
                "fr.core.ftl lacks cancel, done",
            ]),
            "{refused}"
        );
        let untranslated = write_phrases(&locales, &out, false).unwrap();
        assert_eq!(
            untranslated.as_deref(),
            Some("4 texts are not translated and show in English (de: 2, fr: 2)")
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    // Scenario: 256 phrases – one more than a FlatBuffers union holds, and
    // the generated `Phrase` writes itself as one. The build fails saying
    // so, and writes nothing.
    #[test]
    fn more_texts_than_a_union_holds_fail_the_build() {
        let folder = locales("too_many");
        let english: String = (0..256)
            .map(|n| format!("text-n{n} = Text {n}\n"))
            .collect();
        fs::write(folder.join("locales/en.core.ftl"), english).unwrap();
        fs::remove_file(folder.join("locales/de.core.ftl")).unwrap();
        let out = folder.join("out/phrases.rs");
        let refused = write_phrases(&folder.join("locales"), &out, false).unwrap_err();
        assert!(
            matches!(
                refused,
                BuildError::TooManyTexts {
                    count: 256,
                    most: 255
                }
            ),
            "{refused}"
        );
        assert!(!out.exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
