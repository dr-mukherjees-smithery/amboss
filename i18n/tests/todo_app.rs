//! The crate against a fixture app: a to-do list's texts
//! (`todo_app/locales`) and the Rust generated from them
//! (`todo_app/phrases.rs`), included as an app's crate includes its own;
//! and a Rust shell's typed layer of the phrases' schema part with its
//! `CorePhrase::text` (`todo_app/rust_layer.rs`, `todo_app/core_phrase.rs`),
//! included as a Rust shell includes them.

use std::fs;
use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;

mod phrases {
    include!("todo_app/phrases.rs");
}

#[allow(dead_code, reason = "the generated layer: all a shell may read")]
mod layer {
    include!("todo_app/rust_layer.rs");
    include!("todo_app/core_phrase.rs");
}

use amboss_core::flat::FlatBuffer;
use amboss_i18n::{PHRASE_TYPE_VOFFSET, PHRASE_VOFFSET, to_flat};
use amboss_schema::Shape;
use phrases::{Language, Phrase, text};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/todo_app")
}

fn generated() -> String {
    amboss_i18n_catalog::read_locales(&fixture().join("locales"))
        .unwrap()
        .rust_tables()
}

fn language(tag: &str) -> Language {
    let language = Language::from_tag(tag);
    assert_eq!(language.tag(), tag, "the app speaks {tag}");
    language
}

// Scenario (drift): the Rust this test includes is what the catalog
// generates from the fixture's files today. After a change of the
// generator or the files:
// `cargo test -p amboss_i18n --test todo_app -- --ignored regenerate_phrases`.
#[test]
fn the_included_phrases_are_the_generated_ones() {
    let included = fs::read_to_string(fixture().join("phrases.rs")).unwrap();
    assert!(
        included == generated(),
        "tests/todo_app/phrases.rs is stale; regenerate it (see above this test)"
    );
}

// Scenario (not a check – a tool, ignored in a normal run): the fixture's
// files or the generator changed. Run by name, it writes what the catalog
// generates today over `tests/todo_app/phrases.rs`, the file the drift
// test above compares and this test binary includes.
#[test]
#[ignore = "writes tests/todo_app/phrases.rs"]
fn regenerate_phrases() {
    fs::write(fixture().join("phrases.rs"), generated()).unwrap();
}

/// A Rust shell's files of the fixture: its typed layer of the catalog's
/// schema part, read with `amboss_core::flat`, and the layer's
/// `CorePhrase` worded by the tables of `crate::phrases`.
fn generated_rust_shell() -> [(&'static str, String); 2] {
    let catalog = amboss_i18n_catalog::read_locales(&fixture().join("locales")).unwrap();
    let layer =
        amboss_schema::emit_rust(&catalog.schema_part().unwrap(), "amboss_core::flat").unwrap();
    [
        ("rust_layer.rs", layer),
        (
            "core_phrase.rs",
            catalog.rust_typed_phrase("todo_app/locales", "crate::phrases"),
        ),
    ]
}

// Scenario (drift): the Rust shell's files this test includes are what the
// schema and the catalog generate from the fixture's files today. After a
// change of a generator or the files:
// `cargo test -p amboss_i18n --test todo_app -- --ignored regenerate_rust_shell`.
#[test]
fn the_included_rust_shell_files_are_the_generated_ones() {
    for (name, generated) in generated_rust_shell() {
        let included = fs::read_to_string(fixture().join(name)).unwrap();
        assert!(
            included == generated,
            "tests/todo_app/{name} is stale; regenerate it (see above this test)"
        );
    }
}

// Scenario (not a check – a tool, ignored in a normal run): writes the
// Rust shell's files the drift test above compares and this test binary
// includes.
#[test]
#[ignore = "writes tests/todo_app/rust_layer.rs and core_phrase.rs"]
fn regenerate_rust_shell() {
    for (name, generated) in generated_rust_shell() {
        fs::write(fixture().join(name), generated).unwrap();
    }
}

/// The voffset of each field of the table `table` in the catalog's schema
/// part.
fn voffsets(table: &str) -> Vec<(String, u16)> {
    let part = amboss_i18n_catalog::read_locales(&fixture().join("locales"))
        .unwrap()
        .schema_part()
        .unwrap();
    match part.get(table).map(|crossing| &crossing.shape) {
        Some(Shape::Table(fields)) => fields
            .iter()
            .map(|field| (field.name.clone(), field.voffset()))
            .collect(),
        shape => panic!("`{table}` is no table of the part: {shape:?}"),
    }
}

/// The position of `table` in the part's union, from 1: its tag.
fn tag_of(table: &str) -> u8 {
    let part = amboss_i18n_catalog::read_locales(&fixture().join("locales"))
        .unwrap()
        .schema_part()
        .unwrap();
    match part.get("CorePhrase").map(|crossing| &crossing.shape) {
        Some(Shape::Union(members)) => members
            .iter()
            .position(|member| member.table == table)
            .and_then(|index| u8::try_from(index + 1).ok())
            .expect("the table is a member"),
        shape => panic!("`CorePhrase` is no union of the part: {shape:?}"),
    }
}

// Scenario: a phrase with a text and a number written as FlatBuffers, and
// read back with the runtime's checked reader at the slots of the
// catalog's schema part: rooted in `PhraseMessage`, the union's tag is the
// phrase's place in the core's English file, each value at its field's voffset;
// a phrase without values is its tag and an empty table.
#[test]
fn a_phrase_crosses_as_the_bytes_of_the_schema_part() {
    let message = voffsets("PhraseMessage");
    assert_eq!(message, [("phrase".to_string(), PHRASE_VOFFSET)]);
    assert_eq!(PHRASE_TYPE_VOFFSET + 2, PHRASE_VOFFSET);

    let bytes = to_flat(&Phrase::TitleAndDay {
        title: "Reise".into(),
        day: 12,
    });
    let buffer = FlatBuffer::new(&bytes);
    let phrase = buffer
        .root()
        .unwrap()
        .union(PHRASE_TYPE_VOFFSET, PHRASE_VOFFSET)
        .unwrap()
        .expect("the message holds a phrase");
    assert_eq!(phrase.tag, tag_of("CorePhrase_TitleAndDay"));
    assert_eq!(phrase.tag, 3);
    let fields = voffsets("CorePhrase_TitleAndDay");
    assert_eq!(fields, [("title".to_string(), 4), ("day".to_string(), 6)]);
    assert_eq!(phrase.table.string(fields[0].1).unwrap(), Some("Reise"));
    assert_eq!(phrase.table.scalar::<i64>(fields[1].1, 0).unwrap(), 12);

    let bytes = to_flat(&Phrase::Cancel);
    let buffer = FlatBuffer::new(&bytes);
    let phrase = buffer
        .root()
        .unwrap()
        .union(PHRASE_TYPE_VOFFSET, PHRASE_VOFFSET)
        .unwrap()
        .expect("the message holds a phrase");
    assert_eq!(phrase.tag, tag_of("CorePhrase_Cancel"));
    assert_eq!(phrase.table.string(4).unwrap(), None);
}

// Scenario: the languages the app speaks are the files of its `locales/`,
// English first.
#[test]
fn the_languages_are_the_files() {
    let spoken: Vec<&str> = Language::all().map(Language::tag).collect();
    assert_eq!(
        spoken,
        [
            "en", "ar", "de", "de-CH", "fr", "gsw", "he", "ja", "pt-BR", "pt-PT", "ru", "sr",
            "sr-Latn", "zh-Hans", "zh-Hant"
        ]
    );
}

// Scenario: a phrase is worded in its language, its values put in where
// the language wants them; a text the language lacks shows in English.
#[test]
fn a_phrase_is_worded_in_its_language() {
    assert_eq!(text(Language::ENGLISH, &Phrase::Cancel), "Cancel");
    assert_eq!(text(language("de"), &Phrase::Cancel), "Abbrechen");
    assert_eq!(
        text(Language::ENGLISH, &Phrase::DeleteTaskQuestion { number: 3 }),
        "Delete task 3?"
    );
    assert_eq!(
        text(
            language("de"),
            &Phrase::TitleAndDay {
                title: "Reise".into(),
                day: 12
            }
        ),
        "Tag 12 · Reise"
    );
    assert_eq!(text(language("ja"), &Phrase::Cancel), "Cancel");
}

// Scenario: a number takes its language's plural form – two forms in
// English, four in Russian, six in Arabic, one in Japanese; Swiss
// Standard German follows German's rules.
#[test]
fn a_count_takes_its_languages_plural_form() {
    let counted = |tag: &str, count: i64| text(language(tag), &Phrase::TasksCount { count });
    assert_eq!(
        [0, 1, 2, 5].map(|count| counted("en", count)),
        ["0 tasks", "1 task", "2 tasks", "5 tasks"]
    );
    assert_eq!(
        [1, 2, 5, 11, 21, 22].map(|count| counted("ru", count)),
        [
            "1 задача",
            "2 задачи",
            "5 задач",
            "11 задач",
            "21 задача",
            "22 задачи"
        ]
    );
    assert_eq!(
        [0, 1, 2, 5, 11, 100].map(|count| counted("ar", count)),
        [
            "لا مهام (0)",
            "مهمة واحدة (1)",
            "مهمتان (2)",
            "5 مهام",
            "11 مهمةً",
            "100 مهمة"
        ]
    );
    assert_eq!(counted("ja", 1), "タスク1件");
    assert_eq!(counted("ja", 5), "タスク5件");
    assert_eq!(counted("de-CH", 1), "1 Aufgabe");
}

// Scenario: the platform's preferred languages, best first, pick the
// closest language the app speaks; none that fits is English.
#[test]
fn the_closest_spoken_language_is_picked() {
    let picked = |preferred: &[&str]| {
        let preferred: Vec<String> = preferred.iter().map(|tag| (*tag).to_string()).collect();
        Language::negotiate(&preferred).tag()
    };
    assert_eq!(picked(&["de-CH"]), "de-CH");
    assert_eq!(picked(&["de-AT"]), "de");
    assert_eq!(picked(&["gsw-CH"]), "gsw");
    assert_eq!(picked(&["sr-Latn-RS"]), "sr-Latn");
    assert_eq!(picked(&["sr-RS"]), "sr");
    assert_eq!(picked(&["zh-Hant-TW"]), "zh-Hant");
    assert_eq!(picked(&["zh-TW"]), "zh-Hant");
    assert_eq!(picked(&["zh-CN"]), "zh-Hans");
    assert_eq!(picked(&["pt-PT"]), "pt-PT");
    assert_eq!(picked(&["pt"]), "pt-BR");
    assert_eq!(picked(&["iw-IL"]), "he");
    assert_eq!(picked(&["tlh", "fr-CA", "de"]), "fr");
    assert_eq!(picked(&["tlh"]), "en");
    assert_eq!(picked(&[]), "en");
    assert_eq!(Language::from_tag("not a tag").tag(), "en");
}

// Scenario: a Rust shell reads a phrase the core wrote – each kind: without
// values, with a number, with a text and a number, a plural – with its
// typed layer, and words it in every language the app speaks: the text is
// the one the app's tables give, and the phrase made of the layer's member
// is the one written.
#[test]
fn a_rust_shell_words_a_phrase_it_read_as_the_app_does() {
    let phrases = [
        Phrase::Cancel,
        Phrase::DeleteTaskQuestion { number: 3 },
        Phrase::TitleAndDay {
            title: "Reise".into(),
            day: 12,
        },
        Phrase::TasksCount { count: 5 },
    ];
    for phrase in phrases {
        let read = layer::PhraseMessage::from_bytes(&to_flat(&phrase))
            .unwrap()
            .phrase;
        for language in Language::all() {
            assert_eq!(read.text(language), text(language, &phrase));
        }
        assert_eq!(Phrase::from(read), phrase);
    }
}
