//! The Rust typed layer's `TextPhrase` worded: the app's `Phrase` made
//! from it, value by value, and `TextPhrase::text`, which words it as
//! `amboss_i18n::text` words the app's `Phrase` – the same tables, the same
//! text in every language. A Rust shell includes the file beside its
//! layer, in the layer's module.

use std::fmt::Write;

use crate::catalog::{Catalog, Message};
use crate::rust_tables::variant;
use crate::schema::PHRASE_UNION;

impl Catalog {
    /// The file beside the Rust typed layer: `From<TextPhrase>` for the
    /// app's `Phrase` – the `match` exhaustive, so a member without its
    /// phrase does not compile, and a member this build does not know never
    /// reaches it: reading it is an error – and `TextPhrase::text`.
    /// `phrases` is the path of the module that holds the app's `Phrase`,
    /// `Language` and `text` (`app_wiring::i18n`), `source` how the
    /// header names the translation files. Nothing beside the header for a
    /// catalog without texts: its layer holds no `TextPhrase`.
    pub fn rust_typed_phrase(&self, source: &str, phrases: &str) -> String {
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n//\n\
             // The Rust typed layer's `{PHRASE_UNION}` worded by the app's tables:\n\
             // included beside the layer, in its module.\n"
        );
        let messages = self.messages();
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

    use crate::Catalog;
    use crate::test_catalog::three_messages;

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
// The Rust typed layer's `TextPhrase` worded by the app's tables:
// included beside the layer, in its module.

impl ::core::convert::From<TextPhrase> for app_wiring::i18n::Phrase {
    fn from(phrase: TextPhrase) -> Self {
        match phrase {
            TextPhrase::Cancel => Self::Cancel,
            TextPhrase::TaskOn { title, day } => Self::TaskOn { title, day },
            TextPhrase::TasksCount { count } => Self::TasksCount { count },
        }
    }
}

impl TextPhrase {
    /// The phrase in `language`, as the app words its `Phrase`.
    pub fn text(&self, language: app_wiring::i18n::Language) -> String {
        app_wiring::i18n::text(language, &app_wiring::i18n::Phrase::from(self.clone()))
    }
}
"#
        );
    }

    // Scenario: a catalog without texts has no `TextPhrase` in its layer;
    // its typed phrase is the header alone.
    #[test]
    fn a_catalog_without_texts_words_nothing() {
        let empty = Catalog::parse(&[("en", "")]).expect("an empty catalog");
        assert_eq!(
            empty.rust_typed_phrase("i18n/locales", "app_wiring::i18n"),
            "// Generated from i18n/locales. Do not edit.\n//\n// The Rust typed layer's \
             `TextPhrase` worded by the app's tables:\n// included beside the layer, in its \
             module.\n"
        );
    }
}
