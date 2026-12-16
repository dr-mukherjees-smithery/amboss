//! The catalog's phrases as Rust source – a shell text is none of it –:
//! the `Phrase` enum with its ids, its values
//! and the wordings of every language as static tables (`amboss_i18n`'s
//! `Phrases`, which `amboss_i18n::text` words a phrase from), its writer as
//! FlatBuffers (the phrases' part of the schema, `schema`), the app's
//! `Language`, and the list a bridge builds its mirror of `Phrase` from.
//! An app's `build.rs` writes it ([`crate::build_phrases`]) and its crate
//! includes it (`amboss_i18n::include_phrases!`).

use std::fmt::Write;

use crate::catalog::{ArgumentKind, Catalog, Message, Part, PluralCategory, Wording};

impl Catalog {
    /// The Rust source the app's crate includes: the phrases, no shell
    /// text. A catalog without phrases gives a `Phrase` without variants.
    pub fn rust_tables(&self) -> String {
        let mut out = String::new();
        let phrases = self.phrases();
        let messages = phrases.as_slice();
        // A `Phrase` without variants is matched by value: a reference
        // counts as inhabited, so `match self {}` would not compile.
        let matched = if messages.is_empty() {
            "match *self {\n"
        } else {
            "match self {\n"
        };
        let variants = |arm: &dyn Fn(&Message) -> String| -> String {
            messages
                .iter()
                .map(|message| format!("            {},\n", arm(message)))
                .collect()
        };

        out.push_str("/// A text of the app, with the values it is worded with.\n");
        out.push_str("#[derive(Debug, Clone, PartialEq, Eq)]\npub enum Phrase {\n");
        for message in messages {
            let _ = writeln!(out, "    #[doc = {:?}]", english_doc(message));
            let _ = writeln!(out, "    {}{},", variant(message), fields(message, true));
        }
        out.push_str("}\n\nimpl Phrase {\n");

        out.push_str("    /// The phrase's id in the translation files.\n");
        let _ = write!(
            out,
            "    pub fn id(&self) -> &'static str {{\n        {matched}"
        );
        out.push_str(&variants(&|message| {
            format!(
                "Phrase::{}{} => {:?}",
                variant(message),
                wildcard(message),
                message.id()
            )
        }));
        out.push_str("        }\n    }\n");

        out.push_str("}\n\nimpl amboss_i18n::Phrases for Phrase {\n");
        out.push_str("    const TAGS: &'static [&'static str] = &[");
        for language in self.all_languages() {
            let _ = write!(out, "{language:?}, ");
        }
        out.push_str("];\n\n");

        // `PluralCategory` only where a plural names it: unused, the app's
        // build would warn.
        let plural = self.all_languages().any(|language| {
            messages
                .iter()
                .any(|message| matches!(message.wording(language), Some(Wording::Plural { .. })))
        });
        out.push_str("    const TABLES: &'static [&'static [Option<amboss_i18n::Wording>]] = {\n");
        // No import without a wording to name it: unused as well.
        if !messages.is_empty() {
            let _ = writeln!(
                out,
                "        use amboss_i18n::{{Part, {}Wording}};",
                if plural { "PluralCategory, " } else { "" }
            );
        }
        out.push_str("        &[\n");
        for language in self.all_languages() {
            out.push_str("            &[\n");
            for message in messages {
                let _ = writeln!(
                    out,
                    "                {},",
                    message
                        .wording(language)
                        .map_or("None".to_string(), wording)
                );
            }
            out.push_str("            ],\n");
        }
        out.push_str("        ]\n    };\n\n");

        out.push_str("    fn id(&self) -> &'static str {\n        Phrase::id(self)\n    }\n\n");

        let _ = write!(out, "    fn index(&self) -> usize {{\n        {matched}");
        for (index, message) in messages.iter().enumerate() {
            let _ = writeln!(
                out,
                "            Phrase::{}{} => {index},",
                variant(message),
                wildcard(message)
            );
        }
        out.push_str("        }\n    }\n\n");

        let _ = write!(
            out,
            "    fn values(&self) -> Vec<amboss_i18n::Value> {{\n        {matched}"
        );
        out.push_str(&variants(&|message| {
            let values: Vec<String> = message
                .arguments()
                .iter()
                .map(|argument| match argument.kind {
                    ArgumentKind::Number => {
                        format!("amboss_i18n::Value::Number(*{})", argument.name)
                    }
                    ArgumentKind::Text => {
                        format!("amboss_i18n::Value::Text({}.clone())", argument.name)
                    }
                })
                .collect();
            format!(
                "Phrase::{}{} => vec![{}]",
                variant(message),
                fields(message, false),
                values.join(", ")
            )
        }));
        out.push_str("        }\n    }\n\n");

        let _ = write!(
            out,
            "    fn write_flat(\n        &self,\n        \
             {}: &mut amboss_i18n::flatbuffers::FlatBufferBuilder<'_>,\n    \
             ) -> amboss_i18n::PhraseOffset {{\n        {matched}",
            // Unused without a phrase to write.
            if messages.is_empty() { "_fbb" } else { "fbb" }
        );
        for (index, message) in messages.iter().enumerate() {
            out.push_str(&flat_arm(index, message));
        }
        out.push_str("        }\n    }\n}\n\n");

        out.push_str(
            "/// A language the app speaks: one with a file in `locales/`.\n\
             pub type Language = amboss_i18n::Language<Phrase>;\n\n\
             pub use amboss_i18n::text;\n\n",
        );

        out.push_str("/// Hands every phrase to the macro named: its variant and its fields.\n");
        out.push_str("/// A bridge builds its mirror of [`Phrase`] with it.\n");
        out.push_str("#[macro_export]\nmacro_rules! for_each_phrase {\n    ($callback:ident) => {\n        $callback! {\n");
        for message in messages {
            let _ = writeln!(out, "            #[doc = {:?}]", english_doc(message));
            let _ = writeln!(
                out,
                "            {}{},",
                variant(message),
                fields(message, true)
            );
        }
        out.push_str("        }\n    };\n}\n");
        out
    }
}

/// The variant of a message: its id in PascalCase.
pub(crate) fn variant(message: &Message) -> String {
    message
        .id()
        .split('-')
        .map(|word| {
            let mut letters = word.chars();
            letters
                .next()
                .map(|first| first.to_ascii_uppercase().to_string() + letters.as_str())
                .unwrap_or_default()
        })
        .collect()
}

fn fields(message: &Message, typed: bool) -> String {
    if message.arguments().is_empty() {
        return String::new();
    }
    let fields: Vec<String> = message
        .arguments()
        .iter()
        .map(|argument| match (typed, argument.kind) {
            (false, _) => argument.name.clone(),
            (true, ArgumentKind::Number) => format!("{}: i64", argument.name),
            (true, ArgumentKind::Text) => format!("{}: String", argument.name),
        })
        .collect();
    format!(" {{ {} }}", fields.join(", "))
}

/// The arm of `write_flat` for the message at `index`: its table – the
/// texts' strings first, as a FlatBuffer is built, then each value at its
/// slot (voffset `4 + 2·i`, the schema part's) – as the union's member
/// `index + 1`. The values are bound as `<name>_`, a string's offset as
/// `<name>__`: an argument's name (snake-case words) is neither, nor `fbb`
/// or `start`.
fn flat_arm(index: usize, message: &Message) -> String {
    let arguments = message.arguments();
    let pattern = if arguments.is_empty() {
        String::new()
    } else {
        let bound: Vec<String> = arguments
            .iter()
            .map(|argument| format!("{0}: {0}_", argument.name))
            .collect();
        format!(" {{ {} }}", bound.join(", "))
    };
    let mut arm = format!("            Phrase::{}{pattern} => {{\n", variant(message));
    for argument in arguments {
        if argument.kind == ArgumentKind::Text {
            let _ = writeln!(
                arm,
                "                let {0}__ = fbb.create_string({0}_);",
                argument.name
            );
        }
    }
    arm.push_str("                let start = fbb.start_table();\n");
    for (slot, argument) in arguments.iter().enumerate() {
        let voffset = crate::schema::voffset(slot);
        let _ = match argument.kind {
            ArgumentKind::Number => writeln!(
                arm,
                "                fbb.push_slot::<i64>({voffset}, *{}_, 0);",
                argument.name
            ),
            ArgumentKind::Text => writeln!(
                arm,
                "                fbb.push_slot_always({voffset}, {}__);",
                argument.name
            ),
        };
    }
    let _ = writeln!(
        arm,
        "                amboss_i18n::PhraseOffset::new({}, fbb.end_table(start))\n            }}",
        index + 1
    );
    arm
}

fn wildcard(message: &Message) -> &'static str {
    if message.arguments().is_empty() {
        ""
    } else {
        " { .. }"
    }
}

/// The English text as the variant's documentation, arguments as `{name}`.
pub(crate) fn english_doc(message: &Message) -> String {
    message
        .english()
        .general()
        .iter()
        .map(|part| match part {
            Part::Text(text) => text.clone(),
            Part::Argument(index) => message
                .arguments()
                .get(*index)
                .map(|argument| format!("{{{}}}", argument.name))
                .unwrap_or_default(),
        })
        .collect()
}

fn wording(wording: &Wording) -> String {
    match wording {
        Wording::Plain(text) => format!("Some(Wording::Plain({}))", parts(text)),
        Wording::Plural { on, forms } => {
            let forms: Vec<String> = forms
                .iter()
                .map(|(category, text)| {
                    format!(
                        "(PluralCategory::{}, {})",
                        category_variant(*category),
                        parts(text)
                    )
                })
                .collect();
            format!(
                "Some(Wording::Plural {{ on: {on}, forms: &[{}] }})",
                forms.join(", ")
            )
        }
    }
}

fn parts(parts: &[Part]) -> String {
    let parts: Vec<String> = parts
        .iter()
        .map(|part| match part {
            Part::Text(text) => format!("Part::Text({text:?})"),
            Part::Argument(index) => format!("Part::Argument({index})"),
        })
        .collect();
    format!("&[{}]", parts.join(", "))
}

fn category_variant(category: PluralCategory) -> &'static str {
    match category {
        PluralCategory::Zero => "Zero",
        PluralCategory::One => "One",
        PluralCategory::Two => "Two",
        PluralCategory::Few => "Few",
        PluralCategory::Many => "Many",
        PluralCategory::Other => "Other",
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use crate::test_catalog::{core_texts, shell_texts, three_messages, two_kinds};

    // Scenario: a catalog of two phrases beside three shell texts, one of
    // them the only plural. The tables hold the two phrases – variants,
    // wordings, the union's members 1 and 2 – and nothing of a shell
    // text, not the plural's import either.
    #[test]
    fn the_tables_hold_no_shell_text() {
        let tables = two_kinds().rust_tables();
        assert!(
            tables.contains(
                "pub enum Phrase {\n    #[doc = \"Saved\"]\n    Saved,\n    \
                 #[doc = \"Lost {count}\"]\n    Lost { count: i64 },\n}\n"
            ),
            "{tables}"
        );
        assert!(
            tables.contains(
                "            Phrase::Saved => 0,\n            Phrase::Lost { .. } => 1,\n"
            ),
            "{tables}"
        );
        assert!(
            tables.contains("amboss_i18n::PhraseOffset::new(2, fbb.end_table(start))"),
            "{tables}"
        );
        assert!(
            tables.contains(
                "        &[\n            &[\n                \
                 Some(Wording::Plain(&[Part::Text(\"Saved\")])),\n                \
                 Some(Wording::Plain(&[Part::Text(\"Lost \"), Part::Argument(0)])),\n            \
                 ],\n"
            ),
            "{tables}"
        );
        for absent in [
            "TabHome",
            "PhotoOf",
            "PhotosCount",
            "Photo",
            "PluralCategory",
        ] {
            assert!(!tables.contains(absent), "{absent} in {tables}");
        }
    }

    // Scenario: a catalog whose texts are all shell texts. `Phrase` has no
    // variant, and each of its functions matches it by value, which
    // compiles for an enum without variants; nothing is named that would
    // be unused – no import of the wordings' types, no builder.
    #[test]
    fn a_catalog_of_shell_texts_alone_has_a_phrase_without_variants() {
        let catalog = shell_texts("tab-home = Home\n");
        let tables = catalog.rust_tables();
        assert!(tables.contains("pub enum Phrase {\n}\n"), "{tables}");
        assert_eq!(tables.matches("match *self {\n        }").count(), 4);
        assert!(!tables.contains("match self"), "{tables}");
        assert!(tables.contains("        _fbb: &mut"), "{tables}");
        assert!(!tables.contains("use amboss_i18n::{"), "{tables}");
        assert!(!tables.contains("Home"), "{tables}");
    }

    // Scenario: a catalog without a plural – its tables import no
    // `PluralCategory`, which the app's build would warn of unused.
    #[test]
    fn the_tables_without_a_plural_import_no_plural_category() {
        let catalog = core_texts("cancel = Cancel\n");
        let tables = catalog.rust_tables();
        assert!(
            tables.contains("use amboss_i18n::{Part, Wording};"),
            "{tables}"
        );
        assert!(!tables.contains("PluralCategory"), "{tables}");
    }

    // Scenario: the tables of a catalog of three messages – a plain text, a
    // text with two arguments, a plural – in English and German, German
    // lacking the first.
    #[test]
    fn the_tables_hold_every_phrase_and_wording() {
        let tables = three_messages().rust_tables();
        assert_eq!(
            tables,
            r#"/// A text of the app, with the values it is worded with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phrase {
    #[doc = "Cancel"]
    Cancel,
    #[doc = "Task “{title}”, day {day}"]
    TaskOn { title: String, day: i64 },
    #[doc = "{count} tasks"]
    TasksCount { count: i64 },
}

impl Phrase {
    /// The phrase's id in the translation files.
    pub fn id(&self) -> &'static str {
        match self {
            Phrase::Cancel => "cancel",
            Phrase::TaskOn { .. } => "task-on",
            Phrase::TasksCount { .. } => "tasks-count",
        }
    }
}

impl amboss_i18n::Phrases for Phrase {
    const TAGS: &'static [&'static str] = &["en", "de", ];

    const TABLES: &'static [&'static [Option<amboss_i18n::Wording>]] = {
        use amboss_i18n::{Part, PluralCategory, Wording};
        &[
            &[
                Some(Wording::Plain(&[Part::Text("Cancel")])),
                Some(Wording::Plain(&[Part::Text("Task “"), Part::Argument(0), Part::Text("”, day "), Part::Argument(1)])),
                Some(Wording::Plural { on: 0, forms: &[(PluralCategory::One, &[Part::Argument(0), Part::Text(" task")]), (PluralCategory::Other, &[Part::Argument(0), Part::Text(" tasks")])] }),
            ],
            &[
                None,
                Some(Wording::Plain(&[Part::Text("Tag "), Part::Argument(1), Part::Text(": Aufgabe „"), Part::Argument(0), Part::Text("“")])),
                Some(Wording::Plural { on: 0, forms: &[(PluralCategory::One, &[Part::Argument(0), Part::Text(" Aufgabe")]), (PluralCategory::Other, &[Part::Argument(0), Part::Text(" Aufgaben")])] }),
            ],
        ]
    };

    fn id(&self) -> &'static str {
        Phrase::id(self)
    }

    fn index(&self) -> usize {
        match self {
            Phrase::Cancel => 0,
            Phrase::TaskOn { .. } => 1,
            Phrase::TasksCount { .. } => 2,
        }
    }

    fn values(&self) -> Vec<amboss_i18n::Value> {
        match self {
            Phrase::Cancel => vec![],
            Phrase::TaskOn { title, day } => vec![amboss_i18n::Value::Text(title.clone()), amboss_i18n::Value::Number(*day)],
            Phrase::TasksCount { count } => vec![amboss_i18n::Value::Number(*count)],
        }
    }

    fn write_flat(
        &self,
        fbb: &mut amboss_i18n::flatbuffers::FlatBufferBuilder<'_>,
    ) -> amboss_i18n::PhraseOffset {
        match self {
            Phrase::Cancel => {
                let start = fbb.start_table();
                amboss_i18n::PhraseOffset::new(1, fbb.end_table(start))
            }
            Phrase::TaskOn { title: title_, day: day_ } => {
                let title__ = fbb.create_string(title_);
                let start = fbb.start_table();
                fbb.push_slot_always(4, title__);
                fbb.push_slot::<i64>(6, *day_, 0);
                amboss_i18n::PhraseOffset::new(2, fbb.end_table(start))
            }
            Phrase::TasksCount { count: count_ } => {
                let start = fbb.start_table();
                fbb.push_slot::<i64>(4, *count_, 0);
                amboss_i18n::PhraseOffset::new(3, fbb.end_table(start))
            }
        }
    }
}

/// A language the app speaks: one with a file in `locales/`.
pub type Language = amboss_i18n::Language<Phrase>;

pub use amboss_i18n::text;

/// Hands every phrase to the macro named: its variant and its fields.
/// A bridge builds its mirror of [`Phrase`] with it.
#[macro_export]
macro_rules! for_each_phrase {
    ($callback:ident) => {
        $callback! {
            #[doc = "Cancel"]
            Cancel,
            #[doc = "Task “{title}”, day {day}"]
            TaskOn { title: String, day: i64 },
            #[doc = "{count} tasks"]
            TasksCount { count: i64 },
        }
    };
}
"#
        );
    }
}
