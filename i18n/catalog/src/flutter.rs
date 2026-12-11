//! The catalog for a Flutter shell: an `.arb` file per language, which
//! Flutter's `gen-l10n` turns into `AppLocalizations`, and the Dart that
//! words a `Phrase` with it.
//!
//! A message's key is its id in lowerCamelCase – a getter of
//! `AppLocalizations`, or a method taking the arguments in the English
//! text's order. The texts are ICU messages with ICU's quoting, so the
//! app's `l10n.yaml` sets `use-escaping: true`.

use std::fmt::Write;

use amboss_schema::dart::dart_member;

use crate::apple::{camel, json};
use crate::catalog::{ArgumentKind, Catalog, ENGLISH, Message, Part, Wording};
use crate::rust_tables::variant;
use crate::schema::PHRASE_UNION;

/// What the generated Dart names: the two libraries it imports and the
/// bridge's phrase type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlutterImports<'a> {
    /// The bridge's library, where flutter_rust_bridge's phrase type is.
    pub bridge: &'a str,
    /// The library `gen-l10n` writes `AppLocalizations` into.
    pub l10n: &'a str,
    /// The bridge's mirror of the app's `Phrase` as Dart names it:
    /// `Phrase`, unless the bridge has another type of that name –
    /// flutter_rust_bridge knows a type by its bare name, so the mirror
    /// then has one of its own.
    pub phrase: &'a str,
}

/// What the typed `phrase_text.dart` imports: the app's Dart typed layer
/// (`amboss_schema`'s, which holds the phrases' part of the schema) and
/// `AppLocalizations`' library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedFlutterImports<'a> {
    /// The typed layer's library, where the sealed `TextPhrase` is.
    pub layer: &'a str,
    /// The library `gen-l10n` writes `AppLocalizations` into.
    pub l10n: &'a str,
}

/// A text `gen-l10n` cannot be told: its reader takes an apostrophe as
/// part of the quoting where no other character stands before it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{language}.ftl, `{id}`: an apostrophe before a literal brace needs a character before it (Flutter's gen-l10n cannot read it otherwise)"
)]
pub struct ArbError {
    pub language: String,
    pub id: String,
}

impl Catalog {
    /// The `.arb` file's name of a language: `app_en.arb`, `app_de_CH.arb`,
    /// `app_sr_Latn.arb`.
    pub fn flutter_arb_name(language: &str) -> String {
        format!("app_{}.arb", locale(language))
    }

    /// Every `.arb` file as `(name, content)`: one per language, and one
    /// for a bare language the catalog has only with a script or a region
    /// (`app_pt.arb` beside `pt-BR` and `pt-PT`) – `gen-l10n` asks for
    /// that fallback; it holds the texts of the first of them.
    ///
    /// # Errors
    /// As [`Catalog::flutter_arb`].
    pub fn flutter_arbs(&self) -> Result<Vec<(String, String)>, ArbError> {
        let mut bare: Vec<&str> = Vec::new();
        self.all_languages()
            .flat_map(|language| {
                let primary = language.split('-').next().unwrap_or(language);
                let fallback = (primary != language
                    && !self.all_languages().any(|other| other == primary)
                    && !bare.contains(&primary))
                .then(|| {
                    bare.push(primary);
                    primary
                });
                fallback.into_iter().chain([language]).map(move |named| {
                    Ok((Catalog::flutter_arb_name(named), self.arb(named, language)?))
                })
            })
            .collect()
    }

    /// `app_<language>.arb`: the messages the language has. English, the
    /// template, holds every message and says each one's arguments;
    /// `gen-l10n` shows the template's text where a language lacks one.
    ///
    /// # Errors
    /// When a text has an apostrophe before a literal brace with nothing
    /// but apostrophes before it.
    pub fn flutter_arb(&self, language: &str) -> Result<String, ArbError> {
        self.arb(language, language)
    }

    /// The texts of `language` as the file of `named`.
    fn arb(&self, named: &str, language: &str) -> Result<String, ArbError> {
        let mut entries = vec![format!("  \"@@locale\": {}", json(&locale(named)))];
        for message in self.messages() {
            let Some(wording) = message.wording(language) else {
                continue;
            };
            let text = icu_message(message, wording).ok_or_else(|| ArbError {
                language: language.to_string(),
                id: message.id().to_string(),
            })?;
            entries.push(format!("  {}: {}", json(&key(message)), json(&text)));
            if language == ENGLISH && !message.arguments().is_empty() {
                let placeholders: Vec<String> = message
                    .arguments()
                    .iter()
                    .map(|argument| {
                        let kind = match argument.kind {
                            ArgumentKind::Number => "int",
                            ArgumentKind::Text => "String",
                        };
                        format!(
                            "{}: {{ \"type\": \"{kind}\" }}",
                            json(&camel(&argument.name))
                        )
                    })
                    .collect();
                entries.push(format!(
                    "  {}: {{ \"placeholders\": {{ {} }} }}",
                    json(&format!("@{}", key(message))),
                    placeholders.join(", ")
                ));
            }
        }
        Ok(format!("{{\n{}\n}}\n", entries.join(",\n")))
    }

    /// `phrase_text.dart`: `text(l)` on the bridge's phrase type, each
    /// variant worded by `AppLocalizations`. `source` is how the file's
    /// header names the translation files.
    pub fn flutter_phrase_dart(&self, source: &str, imports: &FlutterImports) -> String {
        let FlutterImports {
            bridge,
            l10n,
            phrase,
        } = imports;
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n\n\
             import '{bridge}';\n\
             import '{l10n}';\n\n\
             extension PhraseText on {phrase} {{\n  \
             /// The phrase in the language of [l].\n  \
             String text(AppLocalizations l) => switch (this) {{\n"
        );
        for message in self.messages() {
            let names: Vec<String> = message
                .arguments()
                .iter()
                .map(|argument| camel(&argument.name))
                .collect();
            let fields: Vec<String> = names.iter().map(|name| format!(":final {name}")).collect();
            let call = if names.is_empty() {
                String::new()
            } else {
                format!("({})", names.join(", "))
            };
            let _ = writeln!(
                out,
                "    {phrase}_{}({}) => l.{}{call},",
                variant(message),
                fields.join(", "),
                key(message)
            );
        }
        out.push_str("  };\n}\n");
        out
    }

    /// `phrase_text.dart` over the Dart typed layer: `text(l)` on its
    /// sealed `TextPhrase`, each member worded by `AppLocalizations`, its
    /// values by the layer's names. The switch is exhaustive: a member
    /// without a wording does not compile, and a member this build's
    /// readers do not know never reaches it – reading it throws.
    pub fn flutter_typed_phrase_dart(&self, source: &str, imports: &TypedFlutterImports) -> String {
        let TypedFlutterImports { layer, l10n } = imports;
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n\n\
             import '{layer}';\n\
             import '{l10n}';\n\n\
             extension PhraseText on {PHRASE_UNION} {{\n  \
             /// The phrase in the language of [l].\n  \
             String text(AppLocalizations l) => switch (this) {{\n"
        );
        for message in self.messages() {
            let names: Vec<String> = message
                .arguments()
                .iter()
                .map(|argument| dart_member(&argument.name))
                .collect();
            let fields: Vec<String> = names.iter().map(|name| format!(":final {name}")).collect();
            let call = if names.is_empty() {
                String::new()
            } else {
                format!("({})", names.join(", "))
            };
            let _ = writeln!(
                out,
                "    {PHRASE_UNION}_{}({}) => l.{}{call},",
                variant(message),
                fields.join(", "),
                key(message)
            );
        }
        out.push_str("  };\n}\n");
        out
    }
}

/// A language's tag as `gen-l10n` reads it off the file's name.
fn locale(language: &str) -> String {
    language.replace('-', "_")
}

/// The key of a message: its id in lowerCamelCase.
fn key(message: &Message) -> String {
    camel(&message.id().replace('-', "_"))
}

/// `None` where a text cannot be told ([`icu_literal`]).
fn icu_message(message: &Message, wording: &Wording) -> Option<String> {
    match wording {
        Wording::Plain(parts) => icu_text(message, parts),
        Wording::Plural { on, forms } => {
            let number = message
                .arguments()
                .get(*on)
                .map(|argument| camel(&argument.name))
                .unwrap_or_default();
            let forms: Vec<String> = forms
                .iter()
                .map(|(category, parts)| {
                    Some(format!(
                        "{}{{{}}}",
                        category.name(),
                        icu_text(message, parts)?
                    ))
                })
                .collect::<Option<_>>()?;
            Some(format!("{{{number}, plural, {}}}", forms.join(" ")))
        }
    }
}

/// A text as an ICU message: an argument as `{name}`, a literal as
/// [`icu_literal`] quotes it.
fn icu_text(message: &Message, parts: &[Part]) -> Option<String> {
    parts
        .iter()
        .map(|part| match part {
            Part::Text(text) => icu_literal(text),
            Part::Argument(index) => Some(
                message
                    .arguments()
                    .get(*index)
                    .map(|argument| format!("{{{}}}", camel(&argument.name)))
                    .unwrap_or_default(),
            ),
        })
        .collect()
}

/// A literal with ICU's quoting: an apostrophe doubled, and one quoted
/// stretch around its braces.
///
/// `gen-l10n` reads a doubled apostrophe inside a quoted stretch only
/// after another character of that stretch, and takes a stretch that
/// follows an apostrophe for one more. So the stretch opens at the last
/// character before the first brace that is no apostrophe and follows
/// none; `None` where there is no such character.
fn icu_literal(text: &str) -> Option<String> {
    let doubled = |text: &str| text.replace('\'', "''");
    let braces = ['{', '}'];
    let (Some(first), Some(last)) = (text.find(braces), text.rfind(braces)) else {
        return Some(doubled(text));
    };
    let mut open = None;
    let mut previous = None;
    for (at, c) in text.char_indices().take_while(|(at, _)| *at <= first) {
        if c != '\'' && previous != Some('\'') {
            open = Some(at);
        }
        previous = Some(c);
    }
    let (before, rest) = text.split_at_checked(open?)?;
    // A brace is one byte.
    let (quoted, after) = rest.split_at_checked(last + 1 - before.len())?;
    Some(format!(
        "{}'{}'{}",
        doubled(before),
        doubled(quoted),
        doubled(after)
    ))
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use crate::test_catalog::three_messages;
    use crate::{ArbError, Catalog, FlutterImports, TypedFlutterImports};

    // Scenario: the template of the three messages – a plain text is its
    // key and text, a text with arguments names them in braces and says
    // their types in the English order, a plural is one ICU choice on its
    // number.
    #[test]
    fn the_english_arb_is_the_template() {
        assert_eq!(
            three_messages().flutter_arb("en").unwrap(),
            r#"{
  "@@locale": "en",
  "cancel": "Cancel",
  "taskOn": "Task “{title}”, day {day}",
  "@taskOn": { "placeholders": { "title": { "type": "String" }, "day": { "type": "int" } } },
  "tasksCount": "{count, plural, one{{count} task} other{{count} tasks}}",
  "@tasksCount": { "placeholders": { "count": { "type": "int" } } }
}
"#
        );
    }

    // Scenario: German lacks "cancel", so its file has no such key –
    // `gen-l10n` words it from the template; its arguments stand where
    // German wants them, without metadata.
    #[test]
    fn a_language_holds_the_texts_it_has() {
        assert_eq!(
            three_messages().flutter_arb("de").unwrap(),
            r#"{
  "@@locale": "de",
  "taskOn": "Tag {day}: Aufgabe „{title}“",
  "tasksCount": "{count, plural, one{{count} Aufgabe} other{{count} Aufgaben}}"
}
"#
        );
    }

    // Scenario: a plural has the categories its language's text has – four
    // in Russian where English has two.
    #[test]
    fn a_plural_has_its_languages_categories() {
        let english = "tasks-count = { $count ->\n    [one] { $count } task\n   *[other] { $count } tasks\n}\n";
        let russian = "tasks-count = { $count ->\n    [one] { $count } задача\n    [few] { $count } задачи\n    [many] { $count } задач\n   *[other] { $count } задачи\n}\n";
        let catalog = Catalog::parse(&[("en", english), ("ru", russian)]).unwrap();
        assert_eq!(
            catalog.flutter_arb("ru").unwrap(),
            r#"{
  "@@locale": "ru",
  "tasksCount": "{count, plural, one{{count} задача} few{{count} задачи} many{{count} задач} other{{count} задачи}}"
}
"#
        );
    }

    // Scenario: what ICU would read as syntax is quoted – one stretch
    // from the first brace to the last, opened before an apostrophe that
    // leads to it – and an apostrophe is doubled, in the stretch and
    // outside; an argument's name is lowerCamelCase.
    #[test]
    fn a_text_is_escaped_for_icu() {
        let english = "apostrophe = It's done\n\
            braces = Use {\"{\"}curly{\"}\"} or {\"{\"}{\"}\"}, won't you\n\
            both = It's a'{\"{\"}'{\"}\"}' for { $task_name }\n";
        let catalog = Catalog::parse(&[("en", english)]).unwrap();
        assert_eq!(
            catalog.flutter_arb("en").unwrap(),
            r#"{
  "@@locale": "en",
  "apostrophe": "It''s done",
  "braces": "Use '{curly} or {}', won''t you",
  "both": "It''s 'a''{''}''' for {taskName}",
  "@both": { "placeholders": { "taskName": { "type": "String" } } }
}
"#
        );
    }

    // Scenario: a text opens with an apostrophe and a literal brace. No
    // quoting makes `gen-l10n` read exactly that, so the file is refused
    // with the text's language and id.
    #[test]
    fn an_apostrophe_leading_to_a_brace_alone_is_refused() {
        let catalog = Catalog::parse(&[("en", "quoted = '{\"{\"}x{\"}\"}'\n")]).unwrap();
        assert_eq!(
            catalog.flutter_arb("en"),
            Err(ArbError {
                language: "en".into(),
                id: "quoted".into()
            })
        );
    }

    // Scenario: a language with a script or a region has its file as
    // `gen-l10n` names locales.
    #[test]
    fn a_language_has_its_arb_file() {
        let names: Vec<String> = ["en", "de-CH", "sr-Latn", "zh-Hant"]
            .into_iter()
            .map(Catalog::flutter_arb_name)
            .collect();
        assert_eq!(
            names,
            [
                "app_en.arb",
                "app_de_CH.arb",
                "app_sr_Latn.arb",
                "app_zh_Hant.arb"
            ]
        );
    }

    // Scenario: Portuguese is there for Brazil and Portugal only, German
    // bare and for Switzerland. `gen-l10n` wants a file for the bare
    // language: Portuguese gets one with the first's texts, German has its
    // own.
    #[test]
    fn a_bare_language_has_a_fallback_file() {
        let catalog = Catalog::parse(&[
            ("en", "cancel = Cancel\n"),
            ("de", "cancel = Abbrechen\n"),
            ("de-CH", "cancel = Abbrechen\n"),
            ("pt-BR", "cancel = Cancelar (BR)\n"),
            ("pt-PT", "cancel = Cancelar (PT)\n"),
        ])
        .unwrap();
        let arbs = catalog.flutter_arbs().unwrap();
        let names: Vec<&str> = arbs.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "app_en.arb",
                "app_de.arb",
                "app_de_CH.arb",
                "app_pt.arb",
                "app_pt_BR.arb",
                "app_pt_PT.arb"
            ]
        );
        assert_eq!(
            arbs.get(3).map(|(_, content)| content.as_str()),
            Some("{\n  \"@@locale\": \"pt\",\n  \"cancel\": \"Cancelar (BR)\"\n}\n")
        );
    }

    // Scenario: `Phrase.text` matches each variant's class – a phrase
    // without values calls its getter, one with values its method, the
    // fields in the English order.
    #[test]
    fn the_dart_words_each_variant_by_its_key() {
        assert_eq!(
            three_messages().flutter_phrase_dart(
                "i18n/locales",
                &FlutterImports {
                    bridge: "package:todo/src/rust/api.dart",
                    l10n: "package:todo/l10n/app_localizations.dart",
                    phrase: "Phrase"
                }
            ),
            r#"// Generated from i18n/locales. Do not edit.

import 'package:todo/src/rust/api.dart';
import 'package:todo/l10n/app_localizations.dart';

extension PhraseText on Phrase {
  /// The phrase in the language of [l].
  String text(AppLocalizations l) => switch (this) {
    Phrase_Cancel() => l.cancel,
    Phrase_TaskOn(:final title, :final day) => l.taskOn(title, day),
    Phrase_TasksCount(:final count) => l.tasksCount(count),
  };
}
"#
        );
    }

    // Scenario: the shell reads the app's schema through its typed layer:
    // `text` matches the sealed `TextPhrase`'s classes, binds each value by
    // the layer's field (a keyword escaped as flatc escapes it), and gives
    // `null` for a phrase the build does not know.
    #[test]
    fn the_typed_dart_words_each_member_of_the_layers_union() {
        let catalog = Catalog::parse(&[(
            "en",
            "cancel = Cancel\ntask-on = Task “{ $title }”, day { $day }\nset-to = Set to { $get }\n",
        )])
        .unwrap();
        assert_eq!(
            catalog.flutter_typed_phrase_dart(
                "i18n/locales",
                &TypedFlutterImports {
                    layer: "package:todo/src/amboss/app.dart",
                    l10n: "package:todo/l10n/app_localizations.dart",
                }
            ),
            r#"// Generated from i18n/locales. Do not edit.

import 'package:todo/src/amboss/app.dart';
import 'package:todo/l10n/app_localizations.dart';

extension PhraseText on TextPhrase {
  /// The phrase in the language of [l].
  String text(AppLocalizations l) => switch (this) {
    TextPhrase_Cancel() => l.cancel,
    TextPhrase_TaskOn(:final title, :final day) => l.taskOn(title, day),
    TextPhrase_SetTo(:final $get) => l.setTo($get),
  };
}
"#
        );
    }

    // Scenario: the bridge has a type `Phrase` of its own already (a
    // task's catch phrase), so its mirror of the texts is `TextPhrase`.
    // The Dart extends and matches that type's classes; the keys stay.
    #[test]
    fn the_dart_words_the_bridges_phrase_type_by_its_name() {
        assert_eq!(
            three_messages().flutter_phrase_dart(
                "i18n/locales",
                &FlutterImports {
                    bridge: "package:todo/src/rust/texts.dart",
                    l10n: "package:todo/l10n/app_localizations.dart",
                    phrase: "TextPhrase"
                }
            ),
            r#"// Generated from i18n/locales. Do not edit.

import 'package:todo/src/rust/texts.dart';
import 'package:todo/l10n/app_localizations.dart';

extension PhraseText on TextPhrase {
  /// The phrase in the language of [l].
  String text(AppLocalizations l) => switch (this) {
    TextPhrase_Cancel() => l.cancel,
    TextPhrase_TaskOn(:final title, :final day) => l.taskOn(title, day),
    TextPhrase_TasksCount(:final count) => l.tasksCount(count),
  };
}
"#
        );
    }
}
