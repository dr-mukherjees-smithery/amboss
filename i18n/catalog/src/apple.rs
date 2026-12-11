//! The catalog for the Swift shell: a string catalog
//! (`Localizable.xcstrings`) and the Swift that words a phrase with it –
//! UniFFI's `Phrase` or the Swift typed layer's `TextPhrase`.
//!
//! A message's key is its English text as `String(localized:)` forms it
//! from a Swift string – `%@` for a text, `%lld` for a number, in the
//! text's order – so a view's `Text("Cancel")` or
//! `String(localized: "Delete task \(number)?")` finds it without naming the
//! phrase.

use std::fmt::Write;

use amboss_schema::swift::{swift_case, swift_field};

use crate::catalog::{ArgumentKind, Catalog, ENGLISH, Message, Part, Wording};
use crate::rust_tables::variant;
use crate::schema::PHRASE_UNION;

impl Catalog {
    /// `Localizable.xcstrings`: every message in every language that has
    /// it; a language that lacks one shows the English.
    pub fn apple_string_catalog(&self) -> String {
        let entries: Vec<String> = self
            .messages()
            .iter()
            .map(|message| {
                let localizations: Vec<String> = self
                    .all_languages()
                    .filter_map(|language| {
                        let wording = message.wording(language)?;
                        // A plain English text is the key itself.
                        (language != ENGLISH || matches!(wording, Wording::Plural { .. })).then(
                            || format!("{} : {}", json(language), localization(message, wording)),
                        )
                    })
                    .collect();
                format!(
                    "    {} : {{\n      \"localizations\" : {{\n        {}\n      }}\n    }}",
                    json(&key(message)),
                    localizations.join(",\n        ")
                )
            })
            .collect();
        format!(
            "{{\n  \"sourceLanguage\" : \"en\",\n  \"strings\" : {{\n{}\n  }},\n  \"version\" : \"1.0\"\n}}\n",
            entries.join(",\n")
        )
    }

    /// `Phrase+Text.swift`: `Phrase.text`, each case worded by the string
    /// catalog in the app's language. `source` is how the file's header
    /// names the translation files (their path in the app's repository).
    pub fn apple_phrase_swift(&self, source: &str) -> String {
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n\n\
             import Foundation\n\n\
             extension Phrase {{\n    \
             /// The phrase in the app's language.\n    \
             public var text: String {{\n        switch self {{\n"
        );
        for message in self.messages() {
            let names: Vec<&str> = message
                .arguments()
                .iter()
                .map(|argument| argument.name.as_str())
                .collect();
            let pattern = if names.is_empty() {
                format!("case .{}", case(message))
            } else {
                format!(
                    "case let .{}({})",
                    case(message),
                    names
                        .iter()
                        .map(|name| camel(name))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            let _ = writeln!(
                out,
                "        {pattern}: String(localized: \"{}\")",
                swift_literal(message, camel)
            );
        }
        out.push_str("        }\n    }\n}\n");
        out
    }

    /// `TextPhrase+Text.swift` beside the Swift typed layer, in its module:
    /// `TextPhrase.text`, each case worded by the string catalog in the
    /// app's language, its values bound by the layer's names. The `switch`
    /// is exhaustive: a case without a wording does not compile, and a
    /// member this build's layer does not know never reaches it – reading
    /// it throws. `source` is how the file's header names the translation
    /// files.
    pub fn apple_typed_phrase_swift(&self, source: &str) -> String {
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n\n\
             import Foundation\n\n\
             extension {PHRASE_UNION} {{\n    \
             /// The phrase in the app's language.\n    \
             public var text: Swift.String {{\n        switch self {{\n"
        );
        for message in self.messages() {
            let case = swift_case(&variant(message));
            let names: Vec<String> = message
                .arguments()
                .iter()
                .map(|argument| swift_field(&argument.name))
                .collect();
            let pattern = if names.is_empty() {
                format!("case .{case}")
            } else {
                format!("case let .{case}({})", names.join(", "))
            };
            let _ = writeln!(
                out,
                "        {pattern}: Swift.String(localized: \"{}\")",
                swift_literal(message, swift_field)
            );
        }
        out.push_str("        }\n    }\n}\n");
        out
    }
}

/// The string catalog's key: the general English text as a format.
fn key(message: &Message) -> String {
    format_of(message, message.english().general(), false)
}

fn localization(message: &Message, wording: &Wording) -> String {
    let unit = |parts: &[Part]| {
        format!(
            "{{ \"stringUnit\" : {{ \"state\" : \"translated\", \"value\" : {} }} }}",
            json(&format_of(message, parts, true))
        )
    };
    match wording {
        Wording::Plain(parts) => unit(parts),
        Wording::Plural { forms, .. } => {
            let forms: Vec<String> = forms
                .iter()
                .map(|(category, parts)| format!("{} : {}", json(category.name()), unit(parts)))
                .collect();
            format!(
                "{{ \"variations\" : {{ \"plural\" : {{ {} }} }} }}",
                forms.join(", ")
            )
        }
    }
}

/// A text as a format string. A translation names its arguments by
/// position (`%2$@`) once there are several, as it may order them
/// differently; the key never does.
fn format_of(message: &Message, parts: &[Part], positional: bool) -> String {
    let positional = positional && message.arguments().len() > 1;
    parts
        .iter()
        .map(|part| match part {
            Part::Text(text) => text.replace('%', "%%"),
            Part::Argument(index) => {
                let conversion = match message
                    .arguments()
                    .get(*index)
                    .map(|argument| argument.kind)
                {
                    Some(ArgumentKind::Number) => "lld",
                    _ => "@",
                };
                if positional {
                    format!("%{}${conversion}", index + 1)
                } else {
                    format!("%{conversion}")
                }
            }
        })
        .collect()
}

/// The general English text as the inside of a Swift string literal, its
/// arguments interpolated, each by the name `name` gives it.
fn swift_literal(message: &Message, name: impl Fn(&str) -> String) -> String {
    message
        .english()
        .general()
        .iter()
        .map(|part| match part {
            Part::Text(text) => text.chars().fold(String::new(), |mut literal, c| {
                match c {
                    '\\' => literal.push_str("\\\\"),
                    '"' => literal.push_str("\\\""),
                    '\n' => literal.push_str("\\n"),
                    '\t' => literal.push_str("\\t"),
                    c => literal.push(c),
                }
                literal
            }),
            Part::Argument(index) => message
                .arguments()
                .get(*index)
                .map(|argument| format!("\\({})", name(&argument.name)))
                .unwrap_or_default(),
        })
        .collect()
}

/// The Swift case UniFFI gives a variant: the id in lowerCamelCase.
fn case(message: &Message) -> String {
    camel(&message.id().replace('-', "_"))
}

/// `snake_case` as `lowerCamelCase`.
pub(crate) fn camel(name: &str) -> String {
    name.split('_')
        .enumerate()
        .map(|(index, word)| {
            let mut letters = word.chars();
            match (index, letters.next()) {
                (0, _) | (_, None) => word.to_string(),
                (_, Some(first)) => first.to_ascii_uppercase().to_string() + letters.as_str(),
            }
        })
        .collect()
}

/// `text` as a JSON string.
pub(crate) fn json(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use crate::Catalog;
    use crate::test_catalog::three_messages;

    // Scenario: the string catalog of the three messages – the key is the
    // English format, a translation with several arguments names them by
    // position, a plural has its variations (English too), a text German
    // lacks has no German entry.
    #[test]
    fn the_string_catalog_keys_by_the_english_format() {
        assert_eq!(
            three_messages().apple_string_catalog(),
            r#"{
  "sourceLanguage" : "en",
  "strings" : {
    "Cancel" : {
      "localizations" : {
        
      }
    },
    "Task “%@”, day %lld" : {
      "localizations" : {
        "de" : { "stringUnit" : { "state" : "translated", "value" : "Tag %2$lld: Aufgabe „%1$@“" } }
      }
    },
    "%lld tasks" : {
      "localizations" : {
        "en" : { "variations" : { "plural" : { "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld task" } }, "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld tasks" } } } } },
        "de" : { "variations" : { "plural" : { "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld Aufgabe" } }, "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld Aufgaben" } } } } }
      }
    }
  },
  "version" : "1.0"
}
"#
        );
    }

    // Scenario: `Phrase.text` words each case with the English text the
    // catalog is keyed by.
    #[test]
    fn the_swift_words_each_case_by_its_english_text() {
        assert_eq!(
            three_messages().apple_phrase_swift("i18n/locales"),
            r#"// Generated from i18n/locales. Do not edit.

import Foundation

extension Phrase {
    /// The phrase in the app's language.
    public var text: String {
        switch self {
        case .cancel: String(localized: "Cancel")
        case let .taskOn(title, day): String(localized: "Task “\(title)”, day \(day)")
        case let .tasksCount(count): String(localized: "\(count) tasks")
        }
    }
}
"#
        );
    }

    // Scenario: the shell reads the app's schema through its Swift typed
    // layer: `text` switches over the layer's `TextPhrase` – a phrase
    // without values a case alone –, binds each value by the layer's name
    // (`day_number` lowerCamel, `open` in backticks), and words it with
    // the English text the catalog is keyed by.
    #[test]
    fn the_typed_swift_words_each_case_of_the_layers_union() {
        let catalog = Catalog::parse(&[(
            "en",
            "cancel = Cancel\n\
             task-on = Task “{ $title }”, day { $day }\n\
             set-on = Set on day { $day_number }, else { $open }\n\
             tasks-count = { $count ->\n    [one] { $count } task\n   *[other] { $count } tasks\n}\n",
        )])
        .unwrap();
        assert_eq!(
            catalog.apple_typed_phrase_swift("i18n/locales"),
            r#"// Generated from i18n/locales. Do not edit.

import Foundation

extension TextPhrase {
    /// The phrase in the app's language.
    public var text: Swift.String {
        switch self {
        case .cancel: Swift.String(localized: "Cancel")
        case let .taskOn(title, day): Swift.String(localized: "Task “\(title)”, day \(day)")
        case let .setOn(dayNumber, `open`): Swift.String(localized: "Set on day \(dayNumber), else \(`open`)")
        case let .tasksCount(count): Swift.String(localized: "\(count) tasks")
        }
    }
}
"#
        );
    }
}
