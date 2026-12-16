//! The catalog for the Swift shell: a string catalog
//! (`Localizable.xcstrings`) of every text, the Swift that words a phrase
//! with it – UniFFI's `Phrase` or the Swift typed layer's `CorePhrase` –,
//! and `ShellPhrase`, the shell texts as a type shaped and worded as the
//! layer's `CorePhrase`.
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

/// The type a shell names a shell text by, in Swift and in Kotlin.
pub(crate) const SHELL_TEXT: &str = "ShellPhrase";

impl Catalog {
    /// `Localizable.xcstrings`: every message, phrase and shell text
    /// alike, in every language that has it; a language that lacks one
    /// shows the English.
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

    /// `Phrase+Text.swift`: `Phrase.text`, each case – a phrase; a shell
    /// text is none – worded by the string catalog in the app's language.
    /// `source` is how the file's header names the translation files
    /// (their path in the app's repository).
    pub fn apple_phrase_swift(&self, source: &str) -> String {
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n\n\
             import Foundation\n\n\
             extension Phrase {{\n    \
             /// The phrase in the app's language.\n    \
             public var text: String {{\n        switch self {{\n"
        );
        for message in self.phrases() {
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

    /// `CorePhrase+Text.swift` beside the Swift typed layer, in its module:
    /// `CorePhrase.text`, each case worded by the string catalog in the
    /// app's language, its values bound by the layer's names. The `switch`
    /// is exhaustive: a case without a wording does not compile, and a
    /// member this build's layer does not know never reaches it – reading
    /// it throws. A shell text is no member of the union and has no case
    /// here. `source` is how the file's header names the translation
    /// files.
    pub fn apple_typed_phrase_swift(&self, source: &str) -> String {
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n\n\
             import Foundation\n\n\
             extension {PHRASE_UNION} {{\n    \
             /// The phrase in the app's language.\n    \
             public var text: Swift.String {{\n        switch self {{\n"
        );
        for message in self.phrases() {
            out.push_str(&typed_case(message));
        }
        out.push_str("        }\n    }\n}\n");
        out
    }

    /// `ShellPhrase.swift`: the enum `ShellPhrase`, a case per shell text
    /// holding its values, and `ShellPhrase.text`, each case worded by the
    /// string catalog in the app's language. Cases, labels, value types
    /// and wording are what the Swift typed layer's `CorePhrase` would
    /// have for the same texts, so a text that moves between the two
    /// kinds changes the type's name where a shell names it and nothing
    /// else. For a catalog with shell texts; without one the enum has no
    /// case. `source` is how the file's header names the translation
    /// files.
    pub fn apple_shell_text_swift(&self, source: &str) -> String {
        let shell_texts = self.shell_texts();
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n\n\
             import Foundation\n\n\
             /// A text of the app's shells, with the values it is worded with.\n\
             public enum {SHELL_TEXT}: Swift.Sendable, Swift.Hashable {{\n"
        );
        for message in &shell_texts {
            let values: Vec<String> = message
                .arguments()
                .iter()
                .map(|argument| {
                    let tipe = match argument.kind {
                        ArgumentKind::Number => "Swift.Int64",
                        ArgumentKind::Text => "Swift.String",
                    };
                    format!("{}: {tipe}", swift_field(&argument.name))
                })
                .collect();
            let case = swift_case(&variant(message));
            let _ = if values.is_empty() {
                writeln!(out, "    case {case}")
            } else {
                writeln!(out, "    case {case}({})", values.join(", "))
            };
        }
        out.push_str(
            "\n    /// The text in the app's language.\n    \
             public var text: Swift.String {\n        switch self {\n",
        );
        for message in &shell_texts {
            out.push_str(&typed_case(message));
        }
        out.push_str("        }\n    }\n}\n");
        out
    }
}

/// The arm of a `text` that words `message`'s case of a type shaped as the
/// Swift typed layer shapes a union – the layer's `CorePhrase`, or
/// `ShellPhrase` –, its values bound by the layer's names.
fn typed_case(message: &Message) -> String {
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
    format!(
        "        {pattern}: Swift.String(localized: \"{}\")\n",
        swift_literal(message, swift_field)
    )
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

    use crate::test_catalog::{shell_texts, three_messages, two_kinds};
    use crate::{Catalog, Reach};

    // Scenario: two phrases beside three shell texts, German lacking a
    // shell text. The string catalog holds all five, a shell text keyed
    // and translated as a phrase is.
    #[test]
    fn the_string_catalog_holds_both_kinds() {
        assert_eq!(
            two_kinds().apple_string_catalog(),
            r#"{
  "sourceLanguage" : "en",
  "strings" : {
    "Saved" : {
      "localizations" : {
        "de" : { "stringUnit" : { "state" : "translated", "value" : "Gesichert" } }
      }
    },
    "Lost %lld" : {
      "localizations" : {
        "de" : { "stringUnit" : { "state" : "translated", "value" : "%lld verloren" } }
      }
    },
    "Home" : {
      "localizations" : {
        
      }
    },
    "Photo %@ of %@" : {
      "localizations" : {
        "de" : { "stringUnit" : { "state" : "translated", "value" : "Foto %1$@ von %2$@" } }
      }
    },
    "%lld photos" : {
      "localizations" : {
        "en" : { "variations" : { "plural" : { "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld photo" } }, "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld photos" } } } } },
        "de" : { "variations" : { "plural" : { "one" : { "stringUnit" : { "state" : "translated", "value" : "%lld Foto" } }, "other" : { "stringUnit" : { "state" : "translated", "value" : "%lld Fotos" } } } } }
      }
    }
  },
  "version" : "1.0"
}
"#
        );
    }

    // Scenario: the same catalog's `Phrase.text` and `CorePhrase.text`:
    // the two phrases' cases, none of a shell text – UniFFI's `Phrase`
    // and the layer's union have none.
    #[test]
    fn the_phrases_swift_leaves_the_shell_texts_out() {
        let catalog = two_kinds();
        assert_eq!(
            catalog.apple_phrase_swift("i18n/locales"),
            r#"// Generated from i18n/locales. Do not edit.

import Foundation

extension Phrase {
    /// The phrase in the app's language.
    public var text: String {
        switch self {
        case .saved: String(localized: "Saved")
        case let .lost(count): String(localized: "Lost \(count)")
        }
    }
}
"#
        );
        assert_eq!(
            catalog.apple_typed_phrase_swift("i18n/locales"),
            r#"// Generated from i18n/locales. Do not edit.

import Foundation

extension CorePhrase {
    /// The phrase in the app's language.
    public var text: Swift.String {
        switch self {
        case .saved: Swift.String(localized: "Saved")
        case let .lost(count): Swift.String(localized: "Lost \(count)")
        }
    }
}
"#
        );
    }

    // Scenario: the same catalog's `ShellPhrase`: a case per shell text –
    // one without values a case alone, one with two texts holding them
    // labelled, the plural holding its number as `Int64` –, each worded
    // with the English text the catalog is keyed by, as the typed
    // `CorePhrase.text` words a case; no phrase among them.
    #[test]
    fn the_shell_text_swift_is_an_enum_worded_as_the_typed_phrase() {
        assert_eq!(
            two_kinds().apple_shell_text_swift("i18n/locales"),
            r#"// Generated from i18n/locales. Do not edit.

import Foundation

/// A text of the app's shells, with the values it is worded with.
public enum ShellPhrase: Swift.Sendable, Swift.Hashable {
    case tabHome
    case photoOf(position: Swift.String, total: Swift.String)
    case photosCount(count: Swift.Int64)

    /// The text in the app's language.
    public var text: Swift.String {
        switch self {
        case .tabHome: Swift.String(localized: "Home")
        case let .photoOf(position, total): Swift.String(localized: "Photo \(position) of \(total)")
        case let .photosCount(count): Swift.String(localized: "\(count) photos")
        }
    }
}
"#
        );
    }

    // Scenario: a shell text whose values the layer would name otherwise
    // than the file does – `day_number` lowerCamel, `open` in backticks.
    // The case's labels and the wording's bindings are the layer's names.
    #[test]
    fn the_shell_text_swift_names_values_as_the_layer_does() {
        let catalog = shell_texts("set-on = Set on day { NUMBER($day_number) }, else { $open }\n");
        let swift = catalog.apple_shell_text_swift("i18n/locales");
        assert!(
            swift.contains("    case setOn(dayNumber: Swift.Int64, `open`: Swift.String)\n"),
            "{swift}"
        );
        assert!(
            swift.contains(
                "        case let .setOn(dayNumber, `open`): \
                 Swift.String(localized: \"Set on day \\(dayNumber), else \\(`open`)\")\n"
            ),
            "{swift}"
        );
    }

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
    // layer: `text` switches over the layer's `CorePhrase` – a phrase
    // without values a case alone –, binds each value by the layer's name
    // (`day_number` lowerCamel, `open` in backticks), and words it with
    // the English text the catalog is keyed by.
    #[test]
    fn the_typed_swift_words_each_case_of_the_layers_union() {
        let catalog = Catalog::parse(&[
            (
                "en",
                Reach::Core,
                "cancel = Cancel\n\
             task-on = Task “{ $title }”, day { $day }\n\
             set-on = Set on day { $day_number }, else { $open }\n\
             tasks-count = { $count ->\n    [one] { $count } task\n   *[other] { $count } tasks\n}\n",
            ),
            ("en", Reach::Shell, ""),
        ])
        .unwrap();
        assert_eq!(
            catalog.apple_typed_phrase_swift("i18n/locales"),
            r#"// Generated from i18n/locales. Do not edit.

import Foundation

extension CorePhrase {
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
