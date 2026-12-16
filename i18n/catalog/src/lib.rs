//! An app's translations as a value.
//!
//! The texts live in the app's `locales/`, two Fluent files per language
//! – `<tag>.core.ftl` and `<tag>.shell.ftl` –, English the source.
//! [`Catalog::parse`] reads them and checks
//! each language against English; the emitters turn the catalog into what
//! is built from it: the Rust tables `amboss_i18n` words a phrase from
//! (`rust_tables`), a Swift shell's string catalog and its `Phrase.text` –
//! UniFFI's `Phrase`'s or the Swift typed layer's `CorePhrase`'s (`apple`),
//! an Android shell's `strings.xml`, locale list and
//! `Phrase.text` – UniFFI's `Phrase`'s or the Kotlin typed layer's
//! `CorePhrase`'s (`android`), a Flutter shell's `.arb` files and its
//! `CorePhrase.text` over the Dart typed layer (`flutter`), a Rust shell's `CorePhrase::text` over the
//! Rust typed layer, worded by the app's tables (`rust_typed`), and the
//! phrases' part of the app's FlatBuffers schema – a phrase crossing to a
//! shell as bytes (`schema`).
//!
//! A text is one of two kinds ([`Reach`]), and its file says which. A
//! *phrase* is a text the core tells, a message of `<tag>.core.ftl`: a
//! variant of the generated `Phrase` and a member of the schema's union
//! `CorePhrase`. There are at most [`MOST_PHRASES`] of them, 255, because
//! a FlatBuffers union's type tag is one byte. A *shell text* is one a
//! shell names itself and that never crosses, a message of
//! `<tag>.shell.ftl`; shell texts are not limited. English has the
//! shell's file always and the core's where the core tells something; a
//! plain `<tag>.ftl` is refused. Both kinds are read and checked alike
//! and are in every platform's files – the string catalog, `strings.xml`,
//! the `.arb` files –; a shell text is in no `Phrase`, no table and no
//! union. A Swift or Kotlin shell on
//! its typed layer names one by the generated `ShellPhrase`, shaped and
//! worded as the layer's `CorePhrase`
//! ([`Catalog::apple_shell_text_swift`],
//! [`Catalog::android_shell_text_kotlin`]); a Flutter shell by
//! `AppLocalizations`.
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
    Argument, ArgumentKind, Catalog, CatalogError, ENGLISH, Message, Part, PluralCategory, Reach,
    Wording,
};
pub use files::{
    FileError, read_locales, write_android, write_android_typed, write_apple, write_apple_typed,
    write_flutter_typed, write_rust_typed,
};
pub use flutter::{ArbError, TypedFlutterImports};
pub use schema::{MOST_PHRASES, PHRASE_MESSAGE, PHRASE_UNION};
