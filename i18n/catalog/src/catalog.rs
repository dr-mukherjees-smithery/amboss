use std::collections::BTreeMap;

/// The source language's tag: every message has an English wording, and a
/// language that lacks one shows the English.
pub const ENGLISH: &str = "en";

/// Whether an argument is counted and formatted as a number, or put in as
/// it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgumentKind {
    Number,
    Text,
}

/// A value a message is worded with, named as the Fluent files name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Argument {
    pub name: String,
    pub kind: ArgumentKind,
}

/// A piece of a wording: a literal text, or the argument at this position
/// of the message's [`Message::arguments`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Argument(usize),
}

/// The CLDR plural categories a number falls into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PluralCategory {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

impl PluralCategory {
    pub const ALL: [PluralCategory; 6] = [
        PluralCategory::Zero,
        PluralCategory::One,
        PluralCategory::Two,
        PluralCategory::Few,
        PluralCategory::Many,
        PluralCategory::Other,
    ];

    /// The category's name in CLDR, Fluent, the string catalog and
    /// Android's `quantity`.
    pub fn name(self) -> &'static str {
        match self {
            PluralCategory::Zero => "zero",
            PluralCategory::One => "one",
            PluralCategory::Two => "two",
            PluralCategory::Few => "few",
            PluralCategory::Many => "many",
            PluralCategory::Other => "other",
        }
    }

    pub(crate) fn named(name: &str) -> Option<PluralCategory> {
        PluralCategory::ALL
            .into_iter()
            .find(|category| category.name() == name)
    }
}

/// A message in one language: one text, or one text per plural category
/// of the number argument at `on`. A plural wording always holds
/// [`PluralCategory::Other`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wording {
    Plain(Vec<Part>),
    Plural {
        on: usize,
        forms: BTreeMap<PluralCategory, Vec<Part>>,
    },
}

impl Wording {
    /// The text every number falls back to: the plain one, or the plural's
    /// `other` form.
    pub fn general(&self) -> &[Part] {
        match self {
            Wording::Plain(parts) => parts,
            Wording::Plural { forms, .. } => {
                forms.get(&PluralCategory::Other).map_or(&[], Vec::as_slice)
            }
        }
    }
}

/// How far a text reaches: who names it. The file a text is in says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    /// The core tells it: a variant of the generated `Phrase` and a member
    /// of the schema's union `CorePhrase`, so it may cross to a shell
    /// inside a view. The messages of `<tag>.core.ftl`.
    Core,
    /// A shell names it itself and it never crosses: it is in the
    /// platforms' files and the shells' `ShellPhrase`, and in neither
    /// `Phrase` nor the union. The messages of `<tag>.shell.ftl`.
    Shell,
}

impl Reach {
    /// The part of a file's name that says the reach:
    /// `<tag>.<name>.ftl`.
    pub fn name(self) -> &'static str {
        match self {
            Reach::Core => "core",
            Reach::Shell => "shell",
        }
    }

    pub(crate) fn named(name: &str) -> Option<Reach> {
        [Reach::Core, Reach::Shell]
            .into_iter()
            .find(|reach| reach.name() == name)
    }
}

impl std::fmt::Display for Reach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A text of the app: its id, its reach, its arguments in the order
/// English names them, its English wording and the languages' wordings by
/// tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub(crate) id: String,
    pub(crate) reach: Reach,
    pub(crate) arguments: Vec<Argument>,
    pub(crate) english: Wording,
    pub(crate) translations: BTreeMap<String, Wording>,
}

impl Message {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Whether the text is the core's – a phrase – or a shell text; its
    /// file says so.
    pub fn reach(&self) -> Reach {
        self.reach
    }

    pub fn arguments(&self) -> &[Argument] {
        &self.arguments
    }

    pub fn english(&self) -> &Wording {
        &self.english
    }

    /// The wording in `language`; `None` where the language lacks it.
    pub fn wording(&self, language: &str) -> Option<&Wording> {
        if language == ENGLISH {
            Some(&self.english)
        } else {
            self.translations.get(language)
        }
    }
}

/// Every text of the app in every language. Built by [`Catalog::parse`]
/// only, so each message has its English wording and each translation its
/// message's arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    pub(crate) messages: Vec<Message>,
    pub(crate) languages: Vec<String>,
}

impl Catalog {
    /// The messages of both kinds: the core's, then the shells', each in
    /// its English file's order.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// The phrases ([`Reach::Core`]), in the order of `en.core.ftl`: the
    /// variants of the generated `Phrase` and the members of the schema's
    /// union.
    pub fn phrases(&self) -> Vec<&Message> {
        self.reaching(Reach::Core)
    }

    /// The shell texts ([`Reach::Shell`]), in the order of `en.shell.ftl`:
    /// the cases of the shells' `ShellPhrase`.
    pub fn shell_texts(&self) -> Vec<&Message> {
        self.reaching(Reach::Shell)
    }

    fn reaching(&self, reach: Reach) -> Vec<&Message> {
        self.messages
            .iter()
            .filter(|message| message.reach == reach)
            .collect()
    }

    /// The translated languages' tags, sorted; English is not among them.
    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    /// English first, then the translated languages.
    pub fn all_languages(&self) -> impl Iterator<Item = &str> {
        std::iter::once(ENGLISH).chain(self.languages.iter().map(String::as_str))
    }

    /// The texts a language lacks, as `(language, reach, message id)`: the
    /// reach names the language's file that lacks the text, there or not.
    pub fn missing(&self) -> Vec<(&str, Reach, &str)> {
        self.languages
            .iter()
            .flat_map(|language| {
                self.messages
                    .iter()
                    .filter(move |message| !message.translations.contains_key(language))
                    .map(move |message| (language.as_str(), message.reach, message.id.as_str()))
            })
            .collect()
    }
}

/// Why the translation files are no catalog.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    #[error(
        "there is no English file of the shell's texts (`en.shell.ftl`): English is the source of every text, and every app has shell texts"
    )]
    NoEnglish,
    #[error("{language}.{reach}.ftl is given twice")]
    LanguageTwice { language: String, reach: Reach },
    #[error("`{language}` is no language tag (letters, digits and `-`)")]
    LanguageTag { language: String },
    #[error("{language}.{reach}.ftl, line {line}: this is not Fluent ({reason})")]
    Syntax {
        language: String,
        reach: Reach,
        line: usize,
        reason: String,
    },
    #[error(
        "{language}.{reach}.ftl, `{id}`: {what} is outside the supported Fluent subset (a text with arguments, or one choice on a number)"
    )]
    Unsupported {
        language: String,
        reach: Reach,
        id: String,
        what: String,
    },
    #[error(
        "{language}.{reach}.ftl: `{id}` is no usable id (lower-case words joined by `-`, no keyword)"
    )]
    MessageId {
        language: String,
        reach: Reach,
        id: String,
    },
    #[error(
        "{language}.{reach}.ftl, `{id}`: `${argument}` is no usable argument name (snake_case, no keyword)"
    )]
    ArgumentName {
        language: String,
        reach: Reach,
        id: String,
        argument: String,
    },
    #[error("{language}.{reach}.ftl: `{id}` is there twice")]
    MessageTwice {
        language: String,
        reach: Reach,
        id: String,
    },
    #[error("{language}.{reach}.ftl: `{id}` is not in en.{reach}.ftl")]
    UnknownMessage {
        language: String,
        reach: Reach,
        id: String,
    },
    #[error("{language}.{reach}.ftl, `{id}`: `${argument}` is not an argument of the English text")]
    UnknownArgument {
        language: String,
        reach: Reach,
        id: String,
        argument: String,
    },
    #[error(
        "{language}.{reach}.ftl, `{id}`: the text does not use `${argument}`, the English one does"
    )]
    ArgumentUnused {
        language: String,
        reach: Reach,
        id: String,
        argument: String,
    },
    #[error(
        "{language}.{reach}.ftl, `{id}`: the English text is {english}, this one is not (both a plain text, or both a choice on the number)"
    )]
    ShapeDiffers {
        language: String,
        reach: Reach,
        id: String,
        english: &'static str,
    },
    #[error("{language}.{reach}.ftl, `{id}`: the choice has no `*[other]` form")]
    NoOtherForm {
        language: String,
        reach: Reach,
        id: String,
    },
    #[error(
        "en.{reach}.ftl, `{id}`: the `other` form does not show `${argument}`, the number it is chosen on"
    )]
    PluralNumberNotShown {
        reach: Reach,
        id: String,
        argument: String,
    },
    #[error(
        "`{id}` and `{other}` have the same English text – one id per text, in en.core.ftl and en.shell.ftl together"
    )]
    SameEnglish { id: String, other: String },
    #[error(
        "`{id}` is in {language}.core.ftl and in {language}.shell.ftl – a text is the core's or a shell's"
    )]
    MessageInBoth { language: String, id: String },
}
