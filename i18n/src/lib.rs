//! An app's texts in every language it speaks, worded in Rust.
//!
//! The texts are the app's: `locales/<tag>.core.ftl` – the texts the core
//! tells – and `locales/<tag>.shell.ftl` – the ones a shell names itself –,
//! two Fluent files per language, English the source. Its `build.rs`
//! (`amboss_i18n_catalog::build_phrases`) turns the core's into a `Phrase`
//! enum – one variant per text, its arguments typed – with every language's
//! wordings as static tables, which the app includes with
//! [`include_phrases!`]. This crate is what those tables are made of:
//! [`Language`], a language the app has a file for, and [`text`], a phrase
//! worded in one. A shell that is not Rust shows the platform's own files
//! instead (`amboss_i18n_catalog`'s writers), and is handed a phrase as
//! FlatBuffers ([`to_flat`], [`Phrases::write_flat`]): the union
//! `CorePhrase` of the app's schema, a table per phrase holding its values.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        unsafe_code
    )
)]

mod flat;
mod language;
mod wording;

/// The builder a phrase is written with: the version of `flatc`'s readers
/// the shells read it with (25.9.23).
pub use flatbuffers;

pub use flat::{PHRASE_TYPE_VOFFSET, PHRASE_VOFFSET, PhraseOffset, to_flat};
pub use language::Language;
pub use wording::{Part, PluralCategory, Value, Wording};

/// An app's texts: implemented by its generated `Phrase` enum, and by
/// nothing else.
pub trait Phrases {
    /// The tags of the languages the app speaks, English first.
    const TAGS: &'static [&'static str];
    /// A table per language, in [`Phrases::TAGS`]' order: the wording of
    /// each phrase at its [`Phrases::index`], `None` where the language
    /// lacks it.
    const TABLES: &'static [&'static [Option<Wording>]];

    /// The phrase's id in the translation files.
    fn id(&self) -> &'static str;
    /// The phrase's position in a language's table.
    fn index(&self) -> usize;
    /// The values the phrase is worded with, in the order English names
    /// them.
    fn values(&self) -> Vec<Value>;
    /// Writes the phrase as the union `CorePhrase`: its table, the values
    /// in the order English names them – a number as `long`, a text as
    /// `string`.
    fn write_flat(&self, fbb: &mut flatbuffers::FlatBufferBuilder<'_>) -> PhraseOffset;
}

/// The phrase in `language`; in English where the language lacks it.
pub fn text<P: Phrases>(language: Language<P>, phrase: &P) -> String {
    let wording_in = |language: Language<P>| {
        P::TABLES
            .get(language.index())
            .and_then(|table| table.get(phrase.index()))
            .and_then(Option::as_ref)
            .map(|wording| (language, wording))
    };
    match wording_in(language).or_else(|| wording_in(Language::ENGLISH)) {
        Some((language, wording)) => wording.worded(language.tag(), &phrase.values()),
        None => phrase.id().to_string(),
    }
}

/// Includes what the app's `build.rs` generated: `Phrase`, its
/// `for_each_phrase!`, and `Language` and `text` for it.
#[macro_export]
macro_rules! include_phrases {
    () => {
        include!(concat!(env!("OUT_DIR"), "/phrases.rs"));
    };
}
