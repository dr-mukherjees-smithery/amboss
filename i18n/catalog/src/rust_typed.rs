//! The Rust typed layer's `CorePhrase` worded: the app's `Phrase` made
//! from it, value by value, and `CorePhrase::text`, which words it as
//! `amboss_i18n::text` words the app's `Phrase` – the same tables, the same
//! text in every language. A Rust shell includes the file beside its
//! layer, in the layer's module.

use std::fmt::Write;

use crate::catalog::{Catalog, Message};
use crate::rust_tables::variant;
use crate::schema::PHRASE_UNION;

impl Catalog {
    /// The file beside the Rust typed layer: `From<CorePhrase>` for the
    /// app's `Phrase` – the `match` exhaustive, so a member without its
    /// phrase does not compile, and a member this build does not know never
    /// reaches it: reading it is an error – and `CorePhrase::text`.
    /// `phrases` is the path of the module that holds the app's `Phrase`,
    /// `Language` and `text` (`app_wiring::i18n`), `source` how the
    /// header names the translation files. A shell text is no member of
    /// the union and has no arm. Nothing beside the header for a catalog
    /// without phrases: its layer holds no `CorePhrase`.
    pub fn rust_typed_phrase(&self, source: &str, phrases: &str) -> String {
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n//\n\
             // The Rust typed layer's `{PHRASE_UNION}` worded by the app's tables:\n\
             // included beside the layer, in its module.\n"
        );
        let messages = self.phrases();
        if messages.is_empty() {
            return out;
        }
        let _ = write!(
            out,
            "\nimpl ::core::convert::From<{PHRASE_UNION}> for {phrases}::Phrase {{\n    \
             fn from(phrase: {PHRASE_UNION}) -> Self {{\n        match phrase {{\n"
        );
        for message in messages {
            let fields = fields(message);
            let _ = writeln!(
                out,
                "            {PHRASE_UNION}::{0}{fields} => Self::{0}{fields},",
                variant(message)
            );
        }
        let _ = write!(
            out,
            "        }}\n    }}\n}}\n\n\
             impl {PHRASE_UNION} {{\n    \
             /// The phrase in `language`, as the app words its `Phrase`.\n    \
             pub fn text(&self, language: {phrases}::Language) -> String {{\n        \
             {phrases}::text(language, &{phrases}::Phrase::from(self.clone()))\n    \
             }}\n}}\n"
        );
        out
    }
}

/// The message's values as a pattern and a struct expression alike:
/// ` { title, day }`, nothing for a message without values.
fn fields(message: &Message) -> String {
    let names: Vec<&str> = message
        .arguments()
        .iter()
        .map(|argument| argument.name.as_str())
        .collect();
    if names.is_empty() {
        String::new()
    } else {
        format!(" {{ {} }}", names.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use crate::test_catalog::{shell_texts, three_messages, two_kinds};

    // Scenario: two phrases beside three shell texts. The layer's union
    // holds the two phrases, so the `match` has their two arms and none of
    // a shell text.
    #[test]
    fn the_typed_rust_leaves_the_shell_texts_out() {
        let typed = two_kinds().rust_typed_phrase("i18n/locales", "app_wiring::i18n");
        assert!(
            typed.contains(
                "        match phrase {\n            \
                 CorePhrase::Saved => Self::Saved,\n            \
                 CorePhrase::Lost { count } => Self::Lost { count },\n        }\n"
            ),
            "{typed}"
        );
    }

    // Scenario: a catalog whose texts are all shell texts has no
    // `CorePhrase` in its layer either: the header alone.
    #[test]
    fn a_catalog_of_shell_texts_alone_words_nothing() {
        let catalog = shell_texts("tab-home = Home\n");
        assert!(
            !catalog
                .rust_typed_phrase("i18n/locales", "app_wiring::i18n")
                .contains("impl")
        );
    }

    // Scenario: the typed phrase of the three messages – a text without
    // values, one with a text and a number, a plural – makes each member
    // of the layer's union the app's phrase of the same values, and words
    // it with the app's `text`, through the module the shell names.
    #[test]
    fn the_typed_rust_makes_the_apps_phrase_of_each_member() {
        assert_eq!(
            three_messages().rust_typed_phrase("i18n/locales", "app_wiring::i18n"),
            r#"// Generated from i18n/locales. Do not edit.
//
// The Rust typed layer's `CorePhrase` worded by the app's tables:
// included beside the layer, in its module.

impl ::core::convert::From<CorePhrase> for app_wiring::i18n::Phrase {
    fn from(phrase: CorePhrase) -> Self {
        match phrase {
            CorePhrase::Cancel => Self::Cancel,
            CorePhrase::TaskOn { title, day } => Self::TaskOn { title, day },
            CorePhrase::TasksCount { count } => Self::TasksCount { count },
        }
    }
}

impl CorePhrase {
    /// The phrase in `language`, as the app words its `Phrase`.
    pub fn text(&self, language: app_wiring::i18n::Language) -> String {
        app_wiring::i18n::text(language, &app_wiring::i18n::Phrase::from(self.clone()))
    }
}
"#
        );
    }

    // Scenario: a catalog without texts has no `CorePhrase` in its layer;
    // its typed phrase is the header alone.
    #[test]
    fn a_catalog_without_texts_words_nothing() {
        let empty = shell_texts("");
        assert_eq!(
            empty.rust_typed_phrase("i18n/locales", "app_wiring::i18n"),
            "// Generated from i18n/locales. Do not edit.\n//\n// The Rust typed layer's \
             `CorePhrase` worded by the app's tables:\n// included beside the layer, in its \
             module.\n"
        );
    }
}
