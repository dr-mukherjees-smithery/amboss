//! The catalog for the Android shell: a `strings.xml` per language of
//! every text, the locale list of the per-app language setting, the Kotlin
//! that words a `Phrase` with the resources – UniFFI's `Phrase`, or the
//! `CorePhrase` of the app's Kotlin typed layer (`amboss_schema::kotlin`) –,
//! and `ShellPhrase`, the shell texts as a type shaped and worded as the
//! layer's `CorePhrase`.
//!
//! A message's resource is its id with `_` for `-` (`R.string.…`, or
//! `R.plurals.…` for a plural).

use std::fmt::Write;

use amboss_schema::kotlin::{kotlin_field, kotlin_type};

use crate::apple::{SHELL_TEXT, camel};
use crate::catalog::{ArgumentKind, Catalog, ENGLISH, Message, Part, Wording};
use crate::rust_tables::variant;
use crate::schema::PHRASE_UNION;

/// The two packages the generated Kotlin names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AndroidPackages<'a> {
    /// The package of UniFFI's Kotlin, where `Phrase` is.
    pub bindings: &'a str,
    /// The package of the app's `R`.
    pub resources: &'a str,
}

/// The two packages the typed `PhraseText.kt` names: the app's Kotlin
/// typed layer's, where the sealed `CorePhrase` is, and the app's `R`'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedAndroidPackages<'a> {
    /// The package of the Kotlin typed layer, which the file is in too.
    pub layer: &'a str,
    /// The package of the app's `R`.
    pub resources: &'a str,
}

impl Catalog {
    /// The resource folder of a language under `res/`: `values` for
    /// English, `values-de`, `values-de-rCH`, `values-b+sr+Latn`.
    pub fn android_values_folder(language: &str) -> String {
        if language == ENGLISH {
            return "values".to_string();
        }
        let mut parts = language.split('-');
        // Android still files Hebrew and Indonesian under their old codes.
        let primary = match parts.next() {
            Some("he") => "iw",
            Some("id") => "in",
            Some(primary) => primary,
            None => "",
        };
        let rest: Vec<&str> = parts.collect();
        match rest.as_slice() {
            [] => format!("values-{primary}"),
            [region] if region.len() == 2 => format!("values-{primary}-r{region}"),
            rest => format!("values-b+{primary}+{}", rest.join("+")),
        }
    }

    /// `strings.xml` of a language: the messages it has, phrases and
    /// shell texts alike. English holds every message; Android shows it
    /// where a language lacks one.
    /// `source` is how the file's header names the translation files.
    pub fn android_strings(&self, source: &str, language: &str) -> String {
        let mut out = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
             <!-- Generated from {source}. Do not edit. -->\n\
             <resources>\n"
        );
        for message in self.messages() {
            let name = resource(message);
            match message.wording(language) {
                None => {}
                Some(Wording::Plain(parts)) => {
                    let _ = writeln!(
                        out,
                        "    <string name=\"{name}\">{}</string>",
                        xml_text(message, parts)
                    );
                }
                Some(Wording::Plural { forms, .. }) => {
                    let _ = writeln!(out, "    <plurals name=\"{name}\">");
                    for (category, parts) in forms {
                        let _ = writeln!(
                            out,
                            "        <item quantity=\"{}\">{}</item>",
                            category.name(),
                            xml_text(message, parts)
                        );
                    }
                    out.push_str("    </plurals>\n");
                }
            }
        }
        out.push_str("</resources>\n");
        out
    }

    /// `res/xml/locales_config.xml`: the languages the system's per-app
    /// language setting offers.
    pub fn android_locales_config(&self, source: &str) -> String {
        let mut out = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
             <!-- Generated from {source}. Do not edit. -->\n\
             <locale-config xmlns:android=\"http://schemas.android.com/apk/res/android\">\n"
        );
        for language in self.all_languages() {
            let _ = writeln!(out, "    <locale android:name=\"{language}\" />");
        }
        out.push_str("</locale-config>\n");
        out
    }

    /// `PhraseText.kt`: `Phrase.text(context)`, each case – a phrase; a
    /// shell text is none – worded by the string resources.
    pub fn android_phrase_kotlin(&self, source: &str, packages: &AndroidPackages) -> String {
        let AndroidPackages {
            bindings,
            resources,
        } = packages;
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n\n\
             package {bindings}\n\n\
             import android.content.Context\n\
             import {resources}.R\n\n\
             /** The phrase in the app's language. */\n\
             fun Phrase.text(context: Context): String = when (this) {{\n"
        );
        // UniFFI makes an enum of payload-free variants a Kotlin `enum
        // class`, its entries in SCREAMING_SNAKE_CASE; else a sealed class.
        let phrases = self.phrases();
        let flat = phrases.iter().all(|message| message.arguments().is_empty());
        for message in phrases {
            let call = resource_call(message, "R", "Int", camel);
            let case = if flat {
                format!("Phrase.{}", resource(message).to_uppercase())
            } else {
                format!("is Phrase.{}", variant(message))
            };
            let _ = writeln!(out, "    {case} -> {call}");
        }
        out.push_str("}\n");
        out
    }

    /// `PhraseText.kt` over the Kotlin typed layer: `CorePhrase.text(context)`,
    /// each member worded by the string resources, its values by the
    /// layer's names. The `when` is exhaustive: a member without a wording
    /// does not compile, and a member this build's readers do not know
    /// never reaches it – reading it throws. A shell text is no member of
    /// the union and has no branch here. The file names Android's and
    /// Kotlin's types fully qualified, as the layer does, so an app's type
    /// in the layer's package may be named `Context` or `Int`.
    pub fn android_typed_phrase_kotlin(
        &self,
        source: &str,
        packages: &TypedAndroidPackages,
    ) -> String {
        let TypedAndroidPackages { layer, resources } = packages;
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n\n\
             package {layer}\n\n\
             /** The phrase in the app's language. */\n\
             fun {PHRASE_UNION}.text(context: android.content.Context): kotlin.String =\n    \
             when (this) {{\n"
        );
        let r = format!("{resources}.R");
        for message in self.phrases() {
            out.push_str(&typed_branch(PHRASE_UNION, message, &r));
        }
        out.push_str("    }\n");
        out
    }

    /// `ShellPhrase.kt`, in the Kotlin typed layer's package: the sealed
    /// interface `ShellPhrase`, a class per shell text holding its values –
    /// `ShellPhrase_<Variant>`, a `data object` for a text without values –,
    /// and `ShellPhrase.text(context)`, each worded by the string
    /// resources. Classes, properties, value types and wording are what
    /// the layer's `CorePhrase` would have for the same texts, so a text
    /// that moves between the two kinds changes the type's name where a
    /// shell names it and nothing else. For a catalog with shell texts;
    /// without one the interface has no class. The file names Android's
    /// and Kotlin's types fully qualified, as the layer does.
    pub fn android_shell_text_kotlin(
        &self,
        source: &str,
        packages: &TypedAndroidPackages,
    ) -> String {
        let TypedAndroidPackages { layer, resources } = packages;
        let shell_texts = self.shell_texts();
        let mut out = format!(
            "// Generated from {source}. Do not edit.\n\n\
             package {layer}\n\n\
             /** A text of the app's shells, with the values it is worded with. */\n\
             sealed interface {SHELL_TEXT}\n"
        );
        for message in &shell_texts {
            let class = kotlin_type(&format!("{SHELL_TEXT}_{}", variant(message)));
            let values: Vec<String> = message
                .arguments()
                .iter()
                .map(|argument| {
                    let tipe = match argument.kind {
                        ArgumentKind::Number => "kotlin.Long",
                        ArgumentKind::Text => "kotlin.String",
                    };
                    format!("val {}: {tipe}", kotlin_field(&argument.name))
                })
                .collect();
            let _ = if values.is_empty() {
                writeln!(out, "\ndata object {class} : {SHELL_TEXT}")
            } else {
                writeln!(
                    out,
                    "\ndata class {class}({}) : {SHELL_TEXT}",
                    values.join(", ")
                )
            };
        }
        let _ = write!(
            out,
            "\n/** The text in the app's language. */\n\
             fun {SHELL_TEXT}.text(context: android.content.Context): kotlin.String =\n    \
             when (this) {{\n"
        );
        let r = format!("{resources}.R");
        for message in &shell_texts {
            out.push_str(&typed_branch(SHELL_TEXT, message, &r));
        }
        out.push_str("    }\n");
        out
    }
}

/// The branch of a `text` that words `message`'s class of a sealed
/// interface shaped as the Kotlin typed layer shapes a union – `union` the
/// layer's `CorePhrase`, or `ShellPhrase` –, its values read by the layer's
/// names from the resources of `r`.
fn typed_branch(union: &str, message: &Message, r: &str) -> String {
    let call = resource_call(message, r, "kotlin.Int", |name| {
        format!("this.{}", kotlin_field(name))
    });
    format!(
        "        is {} -> {call}\n",
        kotlin_type(&format!("{union}_{}", variant(message)))
    )
}

/// How a case reads its message's resource of `r`: `getString` with the
/// values, a plural `getQuantityString` by its number (clamped into
/// Android's `int`, named as `int` names Kotlin's `Int`); each value by
/// the name `value` gives the argument's.
fn resource_call(message: &Message, r: &str, int: &str, value: impl Fn(&str) -> String) -> String {
    let name = resource(message);
    let arguments: String = message
        .arguments()
        .iter()
        .map(|argument| format!(", {}", value(&argument.name)))
        .collect();
    match message.english() {
        Wording::Plain(_) => format!("context.getString({r}.string.{name}{arguments})"),
        Wording::Plural { on, .. } => {
            let number = message
                .arguments()
                .get(*on)
                .map(|argument| value(&argument.name))
                .unwrap_or_default();
            format!(
                "context.resources.getQuantityString({r}.plurals.{name}, {number}.coerceIn(0L, {int}.MAX_VALUE.toLong()).toInt(){arguments})"
            )
        }
    }
}

/// The resource name of a message.
fn resource(message: &Message) -> String {
    message.id().replace('-', "_")
}

/// A text as a string resource's content. With arguments it is a format
/// (`%1$s`, `%2$d`, a literal `%` doubled); without, it is read as it is.
fn xml_text(message: &Message, parts: &[Part]) -> String {
    let formatted = !message.arguments().is_empty();
    let text: String = parts
        .iter()
        .map(|part| match part {
            Part::Text(text) if formatted => text.replace('%', "%%"),
            Part::Text(text) => text.clone(),
            Part::Argument(index) => {
                let conversion = match message
                    .arguments()
                    .get(*index)
                    .map(|argument| argument.kind)
                {
                    Some(ArgumentKind::Number) => 'd',
                    _ => 's',
                };
                format!("%{}${conversion}", index + 1)
            }
        })
        .collect();
    let mut out = String::new();
    for (position, c) in text.chars().enumerate() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '@' | '?' if position == 0 => {
                out.push('\\');
                out.push(c);
            }
            // The resource compiler trims and collapses plain spaces.
            ' ' if position == 0 || position + 1 == text.chars().count() => out.push_str("\\u0020"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use crate::test_catalog::{core_texts, shell_texts, three_messages, two_kinds};

    fn typed_packages() -> TypedAndroidPackages<'static> {
        TypedAndroidPackages {
            layer: "app.example.amboss",
            resources: "app.example",
        }
    }

    // Scenario: two phrases beside three shell texts, German lacking a
    // shell text. English's resources hold all five, a shell text a
    // resource by its id as a phrase is – its plural too –; German's hold
    // what it has of both kinds.
    #[test]
    fn the_strings_hold_both_kinds() {
        let catalog = two_kinds();
        assert_eq!(
            catalog.android_strings("i18n/locales", "en"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Generated from i18n/locales. Do not edit. -->
<resources>
    <string name="saved">Saved</string>
    <string name="lost">Lost %1$d</string>
    <string name="tab_home">Home</string>
    <string name="photo_of">Photo %1$s of %2$s</string>
    <plurals name="photos_count">
        <item quantity="one">%1$d photo</item>
        <item quantity="other">%1$d photos</item>
    </plurals>
</resources>
"#
        );
        assert_eq!(
            catalog.android_strings("i18n/locales", "de"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Generated from i18n/locales. Do not edit. -->
<resources>
    <string name="saved">Gesichert</string>
    <string name="lost">%1$d verloren</string>
    <string name="photo_of">Foto %1$s von %2$s</string>
    <plurals name="photos_count">
        <item quantity="one">%1$d Foto</item>
        <item quantity="other">%1$d Fotos</item>
    </plurals>
</resources>
"#
        );
    }

    // Scenario: the same catalog's `Phrase.text` and `CorePhrase.text`:
    // the two phrases' branches, none of a shell text – UniFFI's `Phrase`
    // and the layer's union have none.
    #[test]
    fn the_phrases_kotlin_leaves_the_shell_texts_out() {
        let catalog = two_kinds();
        assert_eq!(
            catalog.android_phrase_kotlin(
                "i18n/locales",
                &AndroidPackages {
                    bindings: "app.example.core",
                    resources: "app.example"
                }
            ),
            r#"// Generated from i18n/locales. Do not edit.

package app.example.core

import android.content.Context
import app.example.R

/** The phrase in the app's language. */
fun Phrase.text(context: Context): String = when (this) {
    is Phrase.Saved -> context.getString(R.string.saved)
    is Phrase.Lost -> context.getString(R.string.lost, count)
}
"#
        );
        assert_eq!(
            catalog.android_typed_phrase_kotlin("i18n/locales", &typed_packages()),
            r#"// Generated from i18n/locales. Do not edit.

package app.example.amboss

/** The phrase in the app's language. */
fun CorePhrase.text(context: android.content.Context): kotlin.String =
    when (this) {
        is CorePhrase_Saved -> context.getString(app.example.R.string.saved)
        is CorePhrase_Lost -> context.getString(app.example.R.string.lost, this.count)
    }
"#
        );
    }

    // Scenario: a phrase without values beside a shell text with one.
    // UniFFI's `Phrase` is an `enum class` by its phrases alone: `text`
    // names the entry, whatever the shell texts hold.
    #[test]
    fn the_kotlin_of_phrases_without_values_ignores_the_shell_texts_values() {
        let catalog = Catalog::parse(&[
            ("en", Reach::Core, "saved = Saved\n"),
            ("en", Reach::Shell, "greeting = Hello { $name }\n"),
        ])
        .unwrap();
        let kotlin = catalog.android_phrase_kotlin(
            "i18n/locales",
            &AndroidPackages {
                bindings: "app.example.core",
                resources: "app.example",
            },
        );
        assert!(
            kotlin.ends_with(
                "= when (this) {\n    Phrase.SAVED -> context.getString(R.string.saved)\n}\n"
            ),
            "{kotlin}"
        );
    }

    // Scenario: the same catalog's `ShellPhrase`, in the layer's package: a
    // class per shell text implementing the sealed interface – one
    // without values a data object, one with two texts a data class of
    // them, the plural holding its number as `Long` –, each worded by its
    // resource as the typed `CorePhrase.text` words a member, the plural by
    // its number; no phrase among them.
    #[test]
    fn the_shell_text_kotlin_is_a_sealed_interface_worded_as_the_typed_phrase() {
        assert_eq!(
            two_kinds().android_shell_text_kotlin("i18n/locales", &typed_packages()),
            r#"// Generated from i18n/locales. Do not edit.

package app.example.amboss

/** A text of the app's shells, with the values it is worded with. */
sealed interface ShellPhrase

data object ShellPhrase_TabHome : ShellPhrase

data class ShellPhrase_PhotoOf(val position: kotlin.String, val total: kotlin.String) : ShellPhrase

data class ShellPhrase_PhotosCount(val count: kotlin.Long) : ShellPhrase

/** The text in the app's language. */
fun ShellPhrase.text(context: android.content.Context): kotlin.String =
    when (this) {
        is ShellPhrase_TabHome -> context.getString(app.example.R.string.tab_home)
        is ShellPhrase_PhotoOf -> context.getString(app.example.R.string.photo_of, this.position, this.total)
        is ShellPhrase_PhotosCount -> context.resources.getQuantityString(app.example.R.plurals.photos_count, this.count.coerceIn(0L, kotlin.Int.MAX_VALUE.toLong()).toInt(), this.count)
    }
"#
        );
    }

    // Scenario: a shell text whose value the layer would name otherwise
    // than the file does – `day_number` lowerCamel. The property and the
    // wording's read are the layer's name.
    #[test]
    fn the_shell_text_kotlin_names_values_as_the_layer_does() {
        let catalog = shell_texts("set-on = Set on day { NUMBER($day_number) }\n");
        let kotlin = catalog.android_shell_text_kotlin("i18n/locales", &typed_packages());
        assert!(
            kotlin.contains(
                "\ndata class ShellPhrase_SetOn(val dayNumber: kotlin.Long) : ShellPhrase\n"
            ),
            "{kotlin}"
        );
        assert!(
            kotlin.contains(
                "is ShellPhrase_SetOn -> context.getString(app.example.R.string.set_on, this.dayNumber)"
            ),
            "{kotlin}"
        );
    }
    use crate::{AndroidPackages, Catalog, Reach, TypedAndroidPackages};

    // Scenario: each language's resource folder, as Android names them.
    #[test]
    fn a_language_has_its_values_folder() {
        let folders: Vec<String> = [
            "en", "de", "de-CH", "gsw", "pt-BR", "sr-Latn", "zh-Hant", "he", "id",
        ]
        .into_iter()
        .map(Catalog::android_values_folder)
        .collect();
        assert_eq!(
            folders,
            [
                "values",
                "values-de",
                "values-de-rCH",
                "values-gsw",
                "values-pt-rBR",
                "values-b+sr+Latn",
                "values-b+zh+Hant",
                "values-iw",
                "values-in"
            ]
        );
    }

    // Scenario: English holds every message, arguments by position, the
    // plural as quantities; German holds what it has.
    #[test]
    fn the_strings_are_resources_by_id() {
        let catalog = three_messages();
        assert_eq!(
            catalog.android_strings("i18n/locales", "en"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Generated from i18n/locales. Do not edit. -->
<resources>
    <string name="cancel">Cancel</string>
    <string name="task_on">Task “%1$s”, day %2$d</string>
    <plurals name="tasks_count">
        <item quantity="one">%1$d task</item>
        <item quantity="other">%1$d tasks</item>
    </plurals>
</resources>
"#
        );
        assert_eq!(
            catalog.android_strings("i18n/locales", "de"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Generated from i18n/locales. Do not edit. -->
<resources>
    <string name="task_on">Tag %2$d: Aufgabe „%1$s“</string>
    <plurals name="tasks_count">
        <item quantity="one">%1$d Aufgabe</item>
        <item quantity="other">%1$d Aufgaben</item>
    </plurals>
</resources>
"#
        );
    }

    // Scenario: what the resource compiler would read otherwise is
    // escaped – quotes, markup, a line break, a percent sign beside an
    // argument, a space at an end.
    #[test]
    fn a_text_is_escaped_for_the_resource_compiler() {
        let english = "plain = It's 100% “fine” & <b>\"so\"</b>\n\
            with-argument = { $name }: 100% \n\
            lines =\n    one\n    two\n\
            leading = {\" \"}@home\n";
        let catalog = core_texts(english);
        assert_eq!(
            catalog.android_strings("i18n/locales", "en"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Generated from i18n/locales. Do not edit. -->
<resources>
    <string name="plain">It\'s 100% “fine” &amp; &lt;b&gt;\"so\"&lt;/b&gt;</string>
    <string name="with_argument">%1$s: 100%%</string>
    <string name="lines">one\ntwo</string>
    <string name="leading">\u0020@home</string>
</resources>
"#
        );
    }

    // Scenario: the locale list names English and every translated
    // language.
    #[test]
    fn the_locale_config_lists_the_languages() {
        assert_eq!(
            three_messages().android_locales_config("i18n/locales"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Generated from i18n/locales. Do not edit. -->
<locale-config xmlns:android="http://schemas.android.com/apk/res/android">
    <locale android:name="en" />
    <locale android:name="de" />
</locale-config>
"#
        );
    }

    // Scenario: a catalog whose phrases carry no value – an app's first
    // texts – crosses UniFFI as a Kotlin `enum class`: `Phrase.text`
    // names its entries, not subclasses.
    #[test]
    fn the_kotlin_of_phrases_without_values_names_the_entries() {
        let catalog = core_texts("app-title = Tally\nstart-failed = No data.\n");
        assert_eq!(
            catalog.android_phrase_kotlin(
                "i18n/locales",
                &AndroidPackages {
                    bindings: "app.example.core",
                    resources: "app.example"
                }
            ),
            r#"// Generated from i18n/locales. Do not edit.

package app.example.core

import android.content.Context
import app.example.R

/** The phrase in the app's language. */
fun Phrase.text(context: Context): String = when (this) {
    Phrase.APP_TITLE -> context.getString(R.string.app_title)
    Phrase.START_FAILED -> context.getString(R.string.start_failed)
}
"#
        );
    }

    // Scenario: `Phrase.text` reads each case's resource, a plural by its
    // number.
    #[test]
    fn the_kotlin_words_each_case_by_its_resource() {
        assert_eq!(
            three_messages().android_phrase_kotlin(
                "i18n/locales",
                &AndroidPackages {
                    bindings: "app.example.core",
                    resources: "app.example"
                }
            ),
            r#"// Generated from i18n/locales. Do not edit.

package app.example.core

import android.content.Context
import app.example.R

/** The phrase in the app's language. */
fun Phrase.text(context: Context): String = when (this) {
    is Phrase.Cancel -> context.getString(R.string.cancel)
    is Phrase.TaskOn -> context.getString(R.string.task_on, title, day)
    is Phrase.TasksCount -> context.resources.getQuantityString(R.plurals.tasks_count, count.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(), count)
}
"#
        );
    }

    // Scenario: the shell reads the app's schema through its Kotlin typed
    // layer: `text` matches the sealed `CorePhrase`'s classes – a phrase
    // without values a data object –, reads each value by the layer's
    // property (`day_number` lowerCamel, as the layer names it), a plural by
    // its number.
    #[test]
    fn the_typed_kotlin_words_each_member_of_the_layers_union() {
        let catalog = Catalog::parse(&[
            (
                "en",
                Reach::Core,
                "cancel = Cancel\n\
             task-on = Task “{ $title }”, day { $day }\n\
             set-on = Set on day { $day_number }\n\
             tasks-count = { $count ->\n    [one] { $count } task\n   *[other] { $count } tasks\n}\n",
            ),
            ("en", Reach::Shell, ""),
        ])
        .unwrap();
        assert_eq!(
            catalog.android_typed_phrase_kotlin(
                "i18n/locales",
                &TypedAndroidPackages {
                    layer: "app.example.amboss",
                    resources: "app.example"
                }
            ),
            r#"// Generated from i18n/locales. Do not edit.

package app.example.amboss

/** The phrase in the app's language. */
fun CorePhrase.text(context: android.content.Context): kotlin.String =
    when (this) {
        is CorePhrase_Cancel -> context.getString(app.example.R.string.cancel)
        is CorePhrase_TaskOn -> context.getString(app.example.R.string.task_on, this.title, this.day)
        is CorePhrase_SetOn -> context.getString(app.example.R.string.set_on, this.dayNumber)
        is CorePhrase_TasksCount -> context.resources.getQuantityString(app.example.R.plurals.tasks_count, this.count.coerceIn(0L, kotlin.Int.MAX_VALUE.toLong()).toInt(), this.count)
    }
"#
        );
    }
}
