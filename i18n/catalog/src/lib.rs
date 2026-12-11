//! An app's translations as a value.
//!
//! The texts live in the app's `locales/<tag>.ftl`, one Fluent file per
//! language, English the source. [`Catalog::parse`] reads them and checks
//! each language against English; the emitters turn the catalog into what
//! is built from it: the Rust tables `amboss_i18n` words a phrase from
//! (`rust_tables`), a Swift shell's string catalog and its `Phrase.text` –
//! UniFFI's `Phrase`'s or the Swift typed layer's `TextPhrase`'s (`apple`),
//! an Android shell's `strings.xml`, locale list and
//! `Phrase.text` – UniFFI's `Phrase`'s or the Kotlin typed layer's
//! `TextPhrase`'s (`android`), a Flutter shell's `.arb` files and its
//! `Phrase.text` (`flutter`), a Rust shell's `TextPhrase::text` over the
//! Rust typed layer, worded by the app's tables (`rust_typed`), and the
//! phrases' part of the app's FlatBuffers schema – a phrase crossing to a
//! shell as bytes (`schema`).
//! The emitters are text in, text out; `files` reads the folder and writes
//! each platform's files (an app's `xtask`), [`build_phrases`] is an app's
//! `build.rs`.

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

pub mod android;
pub mod apple;
mod build_script;
mod catalog;
mod files;
pub mod flutter;
mod parse;
pub mod rust_tables;
pub mod rust_typed;
mod schema;
#[cfg(test)]
mod test_catalog;

pub use android::{AndroidPackages, TypedAndroidPackages};
pub use build_script::{BuildError, build_phrases};
pub use catalog::{
    Argument, ArgumentKind, Catalog, CatalogError, ENGLISH, Message, Part, PluralCategory, Wording,
};
pub use files::{
    FileError, read_locales, write_android, write_android_typed, write_apple, write_apple_typed,
    write_flutter, write_flutter_typed, write_rust_typed,
};
pub use flutter::{ArbError, FlutterImports, TypedFlutterImports};
pub use schema::{MOST_PHRASES, PHRASE_MESSAGE, PHRASE_UNION};
