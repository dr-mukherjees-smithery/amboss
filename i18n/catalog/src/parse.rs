//! Reading the Fluent files into a [`Catalog`].
//!
//! The subset read: a message is a text with arguments (`{ $name }`,
//! `{ NUMBER($name) }`, a quoted literal `{"…"}`), or ONE choice on a
//! number (`{ $count -> [one] … *[other] … }`) with such texts inside.
//! English decides each argument's kind: a number where it is chosen on or
//! written `NUMBER($name)`, else a text.
//!
//! A language's texts are in two files, and the file says each message's
//! reach: the core's texts in `<tag>.core.ftl`, the shell's in
//! `<tag>.shell.ftl`. English has the shell's file always, the core's
//! where the core tells something; a language has either or both, and
//! each of its files is checked against the English one of its reach.
//! Every check holds for both kinds alike.

use std::collections::{BTreeMap, BTreeSet};

use fluent_syntax::ast::{
    Entry, Expression, InlineExpression, Pattern, PatternElement, Variant, VariantKey,
};
use fluent_syntax::parser::parse;
use fluent_syntax::unicode::unescape_unicode_to_string;

use crate::catalog::{
    Argument, ArgumentKind, Catalog, CatalogError, ENGLISH, Message, Part, PluralCategory, Reach,
    Wording,
};

/// Words that are no identifier in Rust, Swift, Kotlin, Java or Dart: an id or
/// an argument named so would not compile in one of the generated files.
const KEYWORDS: &[&str] = &[
    "abstract",
    "as",
    "assert",
    "async",
    "await",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "crate",
    "default",
    "defer",
    "do",
    "double",
    "dyn",
    "else",
    "enum",
    "extends",
    "extension",
    "extern",
    "false",
    "final",
    "finally",
    "float",
    "fn",
    "for",
    "fun",
    "func",
    "goto",
    "guard",
    "if",
    "impl",
    "implements",
    "import",
    "in",
    "init",
    "instanceof",
    "int",
    "interface",
    "internal",
    "is",
    "let",
    "long",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "native",
    "new",
    "nil",
    "null",
    "object",
    "operator",
    "package",
    "private",
    "protected",
    "protocol",
    "pub",
    "public",
    "ref",
    "repeat",
    "rethrow",
    "return",
    "self",
    "short",
    "static",
    "struct",
    "subscript",
    "super",
    "switch",
    "this",
    "throw",
    "throws",
    "trait",
    "true",
    "try",
    "type",
    "typealias",
    "typeof",
    "unsafe",
    "use",
    "val",
    "var",
    "void",
    "volatile",
    "when",
    "where",
    "while",
    "with",
];

impl Catalog {
    /// The catalog of the files given as `(language tag, reach, Fluent
    /// source)`: `(tag, Reach::Shell, …)` is `<tag>.shell.ftl`.
    ///
    /// # Errors
    /// Without the English file of the shell's texts; when a file is not
    /// Fluent or leaves the supported subset; when a language holds a
    /// message in both of its files, one the English file of the same
    /// reach lacks, or words one with other arguments or another shape
    /// than English; when two English messages, of whichever reach, have
    /// the same text.
    pub fn parse(files: &[(&str, Reach, &str)]) -> Result<Catalog, CatalogError> {
        let mut sources = BTreeMap::new();
        for (language, reach, source) in files {
            if !is_language_tag(language) {
                return Err(CatalogError::LanguageTag {
                    language: (*language).to_string(),
                });
            }
            if sources.insert((*language, *reach), *source).is_some() {
                return Err(CatalogError::LanguageTwice {
                    language: (*language).to_string(),
                    reach: *reach,
                });
            }
        }
        if !sources.contains_key(&(ENGLISH, Reach::Shell)) {
            return Err(CatalogError::NoEnglish);
        }
        let mut read = BTreeMap::new();
        for ((language, reach), source) in &sources {
            read.insert((*language, *reach), patterns(language, *reach, source)?);
        }
        for ((language, _), shell) in read.iter().filter(|((_, reach), _)| *reach == Reach::Shell) {
            let core = read.get(&(*language, Reach::Core));
            let both = shell
                .iter()
                .find(|(id, _)| core.is_some_and(|core| core.iter().any(|(other, _)| other == id)));
            if let Some((id, _)) = both {
                return Err(CatalogError::MessageInBoth {
                    language: (*language).to_string(),
                    id: (*id).to_string(),
                });
            }
        }
        let mut messages = english_messages(&read)?;
        let translated = read
            .iter()
            .filter(|((language, _), _)| *language != ENGLISH);
        for ((language, reach), patterns) in translated {
            for (id, pattern) in patterns {
                let reader = Reader {
                    language,
                    reach: *reach,
                    id,
                };
                let message = messages
                    .iter_mut()
                    .find(|message| message.id == *id && message.reach == *reach)
                    .ok_or_else(|| CatalogError::UnknownMessage {
                        language: (*language).to_string(),
                        reach: *reach,
                        id: (*id).to_string(),
                    })?;
                let wording = reader.translation(pattern, message)?;
                if message
                    .translations
                    .insert((*language).to_string(), wording)
                    .is_some()
                {
                    return Err(CatalogError::MessageTwice {
                        language: (*language).to_string(),
                        reach: *reach,
                        id: (*id).to_string(),
                    });
                }
            }
        }
        Ok(Catalog {
            messages,
            languages: read
                .keys()
                .map(|(language, _)| (*language).to_string())
                .filter(|language| language != ENGLISH)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        })
    }
}

fn is_language_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag
            .split('-')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()))
}

fn is_message_id(id: &str) -> bool {
    is_words(id, '-') && !KEYWORDS.contains(&id)
}

fn is_argument_name(name: &str) -> bool {
    is_words(name, '_') && !KEYWORDS.contains(&name)
}

/// Lower-case words of letters and digits, each starting with a letter,
/// joined by `joint`.
fn is_words(name: &str, joint: char) -> bool {
    !name.is_empty()
        && name.split(joint).all(|word| {
            word.starts_with(|c: char| c.is_ascii_lowercase())
                && word
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// The English messages of the files read: the core's, then the shell's.
fn english_messages(read: &Files<'_, '_>) -> Result<Vec<Message>, CatalogError> {
    let mut messages: Vec<Message> = Vec::new();
    let mut texts: BTreeMap<String, String> = BTreeMap::new();
    let english = read
        .iter()
        .filter(|((language, _), _)| *language == ENGLISH);
    for ((_, reach), patterns) in english {
        for (id, pattern) in patterns {
            let reader = Reader {
                language: ENGLISH,
                reach: *reach,
                id,
            };
            if !is_message_id(id) {
                return Err(reader.error_id());
            }
            if messages.iter().any(|message| message.id == *id) {
                return Err(CatalogError::MessageTwice {
                    language: ENGLISH.to_string(),
                    reach: *reach,
                    id: (*id).to_string(),
                });
            }
            let message = reader.english(pattern)?;
            if let Some(other) = texts.insert(english_key(&message), (*id).to_string()) {
                return Err(CatalogError::SameEnglish {
                    id: (*id).to_string(),
                    other,
                });
            }
            messages.push(message);
        }
    }
    Ok(messages)
}

/// What tells two English texts apart: the general wording with its
/// arguments' kinds — the string catalog's key is made of the same.
fn english_key(message: &Message) -> String {
    message
        .english
        .general()
        .iter()
        .map(|part| match part {
            Part::Text(text) => text.clone(),
            Part::Argument(index) => {
                match message.arguments.get(*index).map(|argument| argument.kind) {
                    Some(ArgumentKind::Number) => "\u{0}number".to_string(),
                    _ => "\u{0}text".to_string(),
                }
            }
        })
        .collect()
}

/// A message as its file holds it: its id and its pattern.
type Read<'s> = (&'s str, Pattern<&'s str>);

/// Every file's messages by the file's language and reach: a language's
/// core file before its shell file.
type Files<'l, 's> = BTreeMap<(&'l str, Reach), Vec<Read<'s>>>;

/// A file's messages, in the file's order.
fn patterns<'s>(
    language: &str,
    reach: Reach,
    source: &'s str,
) -> Result<Vec<Read<'s>>, CatalogError> {
    let resource = parse(source).map_err(|(_, errors)| {
        let (position, reason) = errors
            .first()
            .map_or((0, "unreadable".to_string()), |error| {
                (error.pos.start, error.kind.to_string())
            });
        CatalogError::Syntax {
            language: language.to_string(),
            reach,
            line: line_of(source, position),
            reason,
        }
    })?;
    resource
        .body
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Message(message) => {
                let id = message.id.name;
                let unsupported = |what: &str| CatalogError::Unsupported {
                    language: language.to_string(),
                    reach,
                    id: id.to_string(),
                    what: what.to_string(),
                };
                Some(match message.value {
                    _ if !message.attributes.is_empty() => Err(unsupported("an attribute")),
                    None => Err(unsupported("a message without a text")),
                    Some(pattern) => Ok((id, pattern)),
                })
            }
            Entry::Term(term) => Some(Err(CatalogError::Unsupported {
                language: language.to_string(),
                reach,
                id: term.id.name.to_string(),
                what: "a term".to_string(),
            })),
            Entry::Junk { content } => Some(Err(CatalogError::Syntax {
                language: language.to_string(),
                reach,
                line: line_of(source, offset_in(source, content)),
                reason: "unreadable entry".to_string(),
            })),
            Entry::Comment(_) | Entry::GroupComment(_) | Entry::ResourceComment(_) => None,
        })
        .collect()
}

fn line_of(source: &str, position: usize) -> usize {
    source
        .get(..position)
        .map_or(1, |before| before.matches('\n').count() + 1)
}

/// Where `part`, a slice of `source`, starts in it.
fn offset_in(source: &str, part: &str) -> usize {
    (part.as_ptr() as usize).saturating_sub(source.as_ptr() as usize)
}

/// A pattern's shape in the subset: one text, or one choice.
enum Shape<'p, 's> {
    Plain(&'p [PatternElement<&'s str>]),
    Choice {
        selector: &'s str,
        variants: &'p [Variant<&'s str>],
    },
}

/// What an element of a plain text is.
enum Piece<'s> {
    Text(String),
    Argument { name: &'s str, number: bool },
}

/// Reads one message of one language; names both in its errors.
struct Reader<'a> {
    language: &'a str,
    reach: Reach,
    id: &'a str,
}

impl Reader<'_> {
    fn unsupported(&self, what: &str) -> CatalogError {
        CatalogError::Unsupported {
            language: self.language.to_string(),
            reach: self.reach,
            id: self.id.to_string(),
            what: what.to_string(),
        }
    }

    fn error_id(&self) -> CatalogError {
        CatalogError::MessageId {
            language: self.language.to_string(),
            reach: self.reach,
            id: self.id.to_string(),
        }
    }

    fn shape<'p, 's>(&self, pattern: &'p Pattern<&'s str>) -> Result<Shape<'p, 's>, CatalogError> {
        let choice = |element: &'p PatternElement<&'s str>| match element {
            PatternElement::Placeable {
                expression: Expression::Select { selector, variants },
            } => Some((selector, variants.as_slice())),
            _ => None,
        };
        match pattern.elements.as_slice() {
            [only] => match choice(only) {
                Some((selector, variants)) => Ok(Shape::Choice {
                    selector: self.variable(selector)?,
                    variants,
                }),
                None => Ok(Shape::Plain(&pattern.elements)),
            },
            elements if elements.iter().any(|element| choice(element).is_some()) => {
                Err(self.unsupported("a choice beside other text"))
            }
            elements => Ok(Shape::Plain(elements)),
        }
    }

    /// The variable an expression names: `$name` or `NUMBER($name)`.
    fn variable<'s>(
        &self,
        expression: &InlineExpression<&'s str>,
    ) -> Result<&'s str, CatalogError> {
        match self.piece(expression)? {
            Piece::Argument { name, .. } => Ok(name),
            Piece::Text(_) => Err(self.unsupported("a choice on something other than an argument")),
        }
    }

    fn piece<'s>(&self, expression: &InlineExpression<&'s str>) -> Result<Piece<'s>, CatalogError> {
        match expression {
            InlineExpression::VariableReference { id } => Ok(Piece::Argument {
                name: id.name,
                number: false,
            }),
            InlineExpression::FunctionReference { id, arguments } if id.name == "NUMBER" => {
                match (arguments.positional.as_slice(), arguments.named.is_empty()) {
                    ([InlineExpression::VariableReference { id }], true) => Ok(Piece::Argument {
                        name: id.name,
                        number: true,
                    }),
                    _ => Err(self.unsupported("`NUMBER` with anything but one argument")),
                }
            }
            InlineExpression::StringLiteral { value } => {
                Ok(Piece::Text(unescape_unicode_to_string(value).into_owned()))
            }
            InlineExpression::FunctionReference { id, .. } => {
                Err(self.unsupported(&format!("the function `{}`", id.name)))
            }
            InlineExpression::NumberLiteral { .. } => Err(self.unsupported("a number literal")),
            InlineExpression::MessageReference { .. } | InlineExpression::TermReference { .. } => {
                Err(self.unsupported("a reference to another message"))
            }
            InlineExpression::Placeable { .. } => Err(self.unsupported("a nested placeable")),
        }
    }

    fn pieces<'s>(
        &self,
        elements: &[PatternElement<&'s str>],
    ) -> Result<Vec<Piece<'s>>, CatalogError> {
        elements
            .iter()
            .map(|element| match element {
                PatternElement::TextElement { value } => Ok(Piece::Text((*value).to_string())),
                PatternElement::Placeable {
                    expression: Expression::Inline(expression),
                } => self.piece(expression),
                PatternElement::Placeable {
                    expression: Expression::Select { .. },
                } => Err(self.unsupported("a choice inside a choice")),
            })
            .collect()
    }

    /// The plural forms of a choice, `other` first so English names its
    /// arguments in that form's order.
    fn forms<'s>(
        &self,
        variants: &[Variant<&'s str>],
    ) -> Result<Vec<(PluralCategory, Vec<Piece<'s>>)>, CatalogError> {
        let mut forms = variants
            .iter()
            .map(|variant| {
                let category = match &variant.key {
                    VariantKey::Identifier { name } => PluralCategory::named(name),
                    VariantKey::NumberLiteral { .. } => None,
                }
                .ok_or_else(|| {
                    self.unsupported(
                        "a form that is no plural category (zero, one, two, few, many, other)",
                    )
                })?;
                match self.shape(&variant.value)? {
                    Shape::Plain(elements) => Ok((category, self.pieces(elements)?)),
                    Shape::Choice { .. } => Err(self.unsupported("a choice inside a choice")),
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !forms
            .iter()
            .any(|(category, _)| *category == PluralCategory::Other)
        {
            return Err(CatalogError::NoOtherForm {
                language: self.language.to_string(),
                reach: self.reach,
                id: self.id.to_string(),
            });
        }
        forms.sort_by_key(|(category, _)| *category != PluralCategory::Other);
        Ok(forms)
    }

    /// The English message: its arguments are the ones the text names, in
    /// the text's order.
    fn english(&self, pattern: &Pattern<&str>) -> Result<Message, CatalogError> {
        let mut arguments: Vec<Argument> = Vec::new();
        let mut note = |name: &str, number: bool| match arguments
            .iter_mut()
            .find(|argument| argument.name == name)
        {
            Some(argument) if number => argument.kind = ArgumentKind::Number,
            Some(_) => {}
            None => arguments.push(Argument {
                name: name.to_string(),
                kind: if number {
                    ArgumentKind::Number
                } else {
                    ArgumentKind::Text
                },
            }),
        };
        let mut note_all = |pieces: &[Piece]| {
            for piece in pieces {
                if let Piece::Argument { name, number } = piece {
                    note(name, *number);
                }
            }
        };
        match self.shape(pattern)? {
            Shape::Plain(elements) => note_all(&self.pieces(elements)?),
            Shape::Choice { selector, variants } => {
                for (_, pieces) in self.forms(variants)? {
                    note_all(&pieces);
                }
                note(selector, true);
            }
        }
        if let Some(argument) = arguments
            .iter()
            .find(|argument| !is_argument_name(&argument.name))
        {
            return Err(CatalogError::ArgumentName {
                language: self.language.to_string(),
                reach: self.reach,
                id: self.id.to_string(),
                argument: argument.name.clone(),
            });
        }
        let english = self.wording(pattern, &arguments)?;
        if let Wording::Plural { on, .. } = &english
            && !english.general().contains(&Part::Argument(*on))
        {
            return Err(CatalogError::PluralNumberNotShown {
                reach: self.reach,
                id: self.id.to_string(),
                argument: arguments
                    .get(*on)
                    .map(|argument| argument.name.clone())
                    .unwrap_or_default(),
            });
        }
        Ok(Message {
            id: self.id.to_string(),
            reach: self.reach,
            arguments,
            english,
            translations: BTreeMap::new(),
        })
    }

    /// A language's wording of `message`: the same shape, the same
    /// arguments.
    fn translation(
        &self,
        pattern: &Pattern<&str>,
        message: &Message,
    ) -> Result<Wording, CatalogError> {
        let wording = self.wording(pattern, &message.arguments)?;
        let english = match (&message.english, &wording) {
            (Wording::Plain(_), Wording::Plain(_)) => None,
            (Wording::Plural { on: english, .. }, Wording::Plural { on, .. }) if english == on => {
                None
            }
            (Wording::Plain(_), _) => Some("a plain text"),
            (Wording::Plural { .. }, _) => Some("a choice on its number"),
        };
        if let Some(english) = english {
            return Err(CatalogError::ShapeDiffers {
                language: self.language.to_string(),
                reach: self.reach,
                id: self.id.to_string(),
                english,
            });
        }
        let used: BTreeSet<usize> = match &wording {
            Wording::Plain(parts) => arguments_of(parts).collect(),
            Wording::Plural { on, forms } => forms
                .values()
                .flat_map(|parts| arguments_of(parts))
                .chain(std::iter::once(*on))
                .collect(),
        };
        match message
            .arguments
            .iter()
            .enumerate()
            .find(|(index, _)| !used.contains(index))
        {
            Some((_, argument)) => Err(CatalogError::ArgumentUnused {
                language: self.language.to_string(),
                reach: self.reach,
                id: self.id.to_string(),
                argument: argument.name.clone(),
            }),
            None => Ok(wording),
        }
    }

    fn wording(
        &self,
        pattern: &Pattern<&str>,
        arguments: &[Argument],
    ) -> Result<Wording, CatalogError> {
        match self.shape(pattern)? {
            Shape::Plain(elements) => Ok(Wording::Plain(
                self.parts(self.pieces(elements)?, arguments)?,
            )),
            Shape::Choice { selector, variants } => Ok(Wording::Plural {
                on: self.position(selector, arguments)?,
                forms: self
                    .forms(variants)?
                    .into_iter()
                    .map(|(category, pieces)| Ok((category, self.parts(pieces, arguments)?)))
                    .collect::<Result<_, CatalogError>>()?,
            }),
        }
    }

    fn position(&self, name: &str, arguments: &[Argument]) -> Result<usize, CatalogError> {
        arguments
            .iter()
            .position(|argument| argument.name == name)
            .ok_or_else(|| CatalogError::UnknownArgument {
                language: self.language.to_string(),
                reach: self.reach,
                id: self.id.to_string(),
                argument: name.to_string(),
            })
    }

    /// The pieces as parts, neighbouring texts joined.
    fn parts(&self, pieces: Vec<Piece>, arguments: &[Argument]) -> Result<Vec<Part>, CatalogError> {
        pieces.into_iter().try_fold(Vec::new(), |mut parts, piece| {
            match (piece, parts.last_mut()) {
                (Piece::Text(text), Some(Part::Text(before))) => before.push_str(&text),
                (Piece::Text(text), _) => parts.push(Part::Text(text)),
                (Piece::Argument { name, .. }, _) => {
                    parts.push(Part::Argument(self.position(name, arguments)?))
                }
            }
            Ok(parts)
        })
    }
}

fn arguments_of(parts: &[Part]) -> impl Iterator<Item = usize> {
    parts.iter().filter_map(|part| match part {
        Part::Argument(index) => Some(*index),
        Part::Text(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn text(text: &str) -> Part {
        Part::Text(text.to_string())
    }

    fn catalog(files: &[(&str, Reach, &str)]) -> Catalog {
        Catalog::parse(files).expect("a catalog")
    }

    fn error(files: &[(&str, Reach, &str)]) -> CatalogError {
        Catalog::parse(files).expect_err("no catalog")
    }

    // Scenario: a text without arguments is its id and its text; the
    // languages are the files beside English.
    #[test]
    fn a_plain_text_is_read() {
        let catalog = catalog(&[
            ("en", Reach::Shell, "cancel = Cancel\n"),
            ("de", Reach::Shell, "cancel = Abbrechen\n"),
        ]);
        let message = catalog.messages().first().unwrap();
        assert_eq!(message.id(), "cancel");
        assert_eq!(message.arguments(), &[]);
        assert_eq!(message.english(), &Wording::Plain(vec![text("Cancel")]));
        assert_eq!(
            message.wording("de"),
            Some(&Wording::Plain(vec![text("Abbrechen")]))
        );
        assert_eq!(catalog.languages(), &["de".to_string()]);
    }

    // Scenario: English names the arguments in its text's order; `NUMBER`
    // makes one a number, any other is a text. A language may order them
    // differently.
    #[test]
    fn arguments_are_named_and_typed_by_english() {
        let catalog = catalog(&[
            (
                "en",
                Reach::Shell,
                "task-on = Task { $title }, day { NUMBER($day) }\n",
            ),
            (
                "ja",
                Reach::Shell,
                "task-on = { $day }日のタスク「{ $title }」\n",
            ),
        ]);
        let message = catalog.messages().first().unwrap();
        assert_eq!(
            message.arguments(),
            &[
                Argument {
                    name: "title".into(),
                    kind: ArgumentKind::Text
                },
                Argument {
                    name: "day".into(),
                    kind: ArgumentKind::Number
                },
            ]
        );
        assert_eq!(
            message.english(),
            &Wording::Plain(vec![
                text("Task "),
                Part::Argument(0),
                text(", day "),
                Part::Argument(1)
            ])
        );
        assert_eq!(
            message.wording("ja"),
            Some(&Wording::Plain(vec![
                Part::Argument(1),
                text("日のタスク「"),
                Part::Argument(0),
                text("」")
            ]))
        );
    }

    // Scenario: a choice on a number is a plural wording, one text per
    // category; a language has its own categories.
    #[test]
    fn a_choice_on_a_number_is_a_plural() {
        let english = "tasks-count = { $count ->\n    [one] { $count } task\n   *[other] { $count } tasks\n}\n";
        let japanese = "tasks-count = { $count ->\n   *[other] タスク{ $count }件\n}\n";
        let catalog = catalog(&[
            ("en", Reach::Shell, english),
            ("ja", Reach::Shell, japanese),
        ]);
        let message = catalog.messages().first().unwrap();
        assert_eq!(
            message.arguments(),
            &[Argument {
                name: "count".into(),
                kind: ArgumentKind::Number
            }]
        );
        assert_eq!(
            message.english(),
            &Wording::Plural {
                on: 0,
                forms: BTreeMap::from([
                    (PluralCategory::One, vec![Part::Argument(0), text(" task")]),
                    (
                        PluralCategory::Other,
                        vec![Part::Argument(0), text(" tasks")]
                    ),
                ])
            }
        );
        assert_eq!(
            message.wording("ja"),
            Some(&Wording::Plural {
                on: 0,
                forms: BTreeMap::from([(
                    PluralCategory::Other,
                    vec![text("タスク"), Part::Argument(0), text("件")]
                )])
            })
        );
    }

    // Scenario: a text over several lines keeps its line break; a quoted
    // literal is text (a brace, a leading space).
    #[test]
    fn lines_and_literals_are_text() {
        let catalog = catalog(&[(
            "en",
            Reach::Shell,
            "used-up =\n    # Free tasks used up\n    You have **16 tasks**.\nbraces = {\" \"}a {\"{\"}b{\"}\"}\n",
        )]);
        let wordings: Vec<_> = catalog.messages().iter().map(Message::english).collect();
        assert_eq!(
            wordings,
            vec![
                &Wording::Plain(vec![text("# Free tasks used up\nYou have **16 tasks**.")]),
                &Wording::Plain(vec![text(" a {b}")]),
            ]
        );
    }

    // Scenario: what a language lacks is listed; English lacks nothing.
    #[test]
    fn missing_texts_are_listed_per_language() {
        let catalog = catalog(&[
            ("en", Reach::Shell, "cancel = Cancel\ndone = Done\n"),
            ("de", Reach::Shell, "done = Fertig\n"),
            ("fr", Reach::Shell, "cancel = Annuler\ndone = OK\n"),
        ]);
        assert_eq!(catalog.missing(), vec![("de", Reach::Shell, "cancel")]);
    }

    fn ids<'c>(messages: &[&'c Message]) -> Vec<&'c str> {
        messages.iter().map(|message| message.id()).collect()
    }

    // Scenario: English with two texts in the core's file and two in the
    // shell's, given shell first. The core's are phrases, the shell's
    // shell texts; `messages` holds the core's, then the shell's, each in
    // its file's order.
    #[test]
    fn the_file_parts_the_shell_texts_from_the_phrases() {
        let catalog = catalog(&[
            ("en", Reach::Shell, "tab-home = Home\ntab-photos = Photos\n"),
            ("en", Reach::Core, "saved = Saved\nlost = Lost\n"),
        ]);
        assert_eq!(ids(&catalog.phrases()), ["saved", "lost"]);
        assert_eq!(ids(&catalog.shell_texts()), ["tab-home", "tab-photos"]);
        let reaches: Vec<(&str, Reach)> = catalog
            .messages()
            .iter()
            .map(|message| (message.id(), message.reach()))
            .collect();
        assert_eq!(
            reaches,
            [
                ("saved", Reach::Core),
                ("lost", Reach::Core),
                ("tab-home", Reach::Shell),
                ("tab-photos", Reach::Shell),
            ]
        );
    }

    // Scenario: the shell's English file with a comment of each level
    // that names a reach – `## core` among them – and no core file. A
    // comment says nothing of a text's reach: every text is a shell text.
    #[test]
    fn a_comment_says_nothing_of_the_reach() {
        let english = "### core\n\
            ## core\n\
            cancel = Cancel\n\
            ## phrases\n\
            # core\n\
            done = Done\n";
        let catalog = catalog(&[("en", Reach::Shell, english)]);
        assert_eq!(ids(&catalog.shell_texts()), ["cancel", "done"]);
        assert_eq!(ids(&catalog.phrases()), Vec::<&str>::new());
    }

    // Scenario: English without the shell's file – no file at all, the
    // core's alone, a translation's shell file alone. Refused: the shell's
    // English file is the one every app has. With it and no core file the
    // catalog holds no phrase.
    #[test]
    fn english_has_the_shells_file_always_and_the_cores_or_not() {
        assert_eq!(error(&[]), CatalogError::NoEnglish);
        assert_eq!(
            error(&[("en", Reach::Core, "saved = Saved\n")]),
            CatalogError::NoEnglish
        );
        assert_eq!(
            error(&[("de", Reach::Shell, "cancel = Abbrechen\n")]),
            CatalogError::NoEnglish
        );
        let catalog = catalog(&[("en", Reach::Shell, "tab-home = Home\n")]);
        assert_eq!(ids(&catalog.phrases()), Vec::<&str>::new());
        assert_eq!(catalog.messages().len(), 1);
    }

    // Scenario: English with a phrase and two shell texts; German has the
    // core's file alone, French the shell's alone with one of its two
    // texts, Italian a core file without a text. All three are languages
    // of the catalog, and what each lacks is told with the reach of the
    // file that lacks it – a file that is not there lacks every text of
    // its reach.
    #[test]
    fn a_language_is_there_with_either_file_and_lacks_the_rest() {
        let catalog = catalog(&[
            ("en", Reach::Core, "saved = Saved\n"),
            ("en", Reach::Shell, "tab-home = Home\nback = Back\n"),
            ("de", Reach::Core, "saved = Gesichert\n"),
            ("fr", Reach::Shell, "back = Retour\n"),
            ("it", Reach::Core, ""),
        ]);
        assert_eq!(catalog.languages(), &["de", "fr", "it"]);
        assert_eq!(
            catalog.missing(),
            vec![
                ("de", Reach::Shell, "tab-home"),
                ("de", Reach::Shell, "back"),
                ("fr", Reach::Core, "saved"),
                ("fr", Reach::Shell, "tab-home"),
                ("it", Reach::Core, "saved"),
                ("it", Reach::Shell, "tab-home"),
                ("it", Reach::Shell, "back"),
            ]
        );
    }

    // Scenario: German words English's phrase in its shell file, and
    // English's shell text in its core file. Each is refused as a text
    // the English file of the same reach does not hold: a translation is
    // in the file its English text is in.
    #[test]
    fn a_translation_is_in_the_file_of_its_english_text() {
        let english = [
            ("en", Reach::Core, "saved = Saved\n"),
            ("en", Reach::Shell, "tab-home = Home\n"),
        ];
        let refused = error(&[
            english[0],
            english[1],
            ("de", Reach::Shell, "saved = Gut\n"),
        ]);
        assert_eq!(
            refused,
            CatalogError::UnknownMessage {
                language: "de".into(),
                reach: Reach::Shell,
                id: "saved".into()
            }
        );
        assert_eq!(
            refused.to_string(),
            "de.shell.ftl: `saved` is not in en.shell.ftl"
        );
        assert_eq!(
            error(&[
                english[0],
                english[1],
                ("de", Reach::Core, "tab-home = Start\n")
            ]),
            CatalogError::UnknownMessage {
                language: "de".into(),
                reach: Reach::Core,
                id: "tab-home".into()
            }
        );
    }

    // Scenario: an id in both files of English, then – English sound – in
    // both files of German. Each is refused naming the language's two
    // files: a text is the core's or a shell's.
    #[test]
    fn an_id_in_both_files_of_a_language_is_refused() {
        let refused = error(&[
            ("en", Reach::Core, "cancel = Cancel\n"),
            ("en", Reach::Shell, "cancel = Stop\n"),
        ]);
        assert_eq!(
            refused,
            CatalogError::MessageInBoth {
                language: "en".into(),
                id: "cancel".into()
            }
        );
        assert_eq!(
            refused.to_string(),
            "`cancel` is in en.core.ftl and in en.shell.ftl – a text is the core's or a shell's"
        );
        assert_eq!(
            error(&[
                ("en", Reach::Core, "cancel = Cancel\n"),
                ("en", Reach::Shell, "tab-home = Home\n"),
                ("de", Reach::Core, "cancel = Abbrechen\n"),
                ("de", Reach::Shell, "tab-home = Start\ncancel = Abbruch\n"),
            ]),
            CatalogError::MessageInBoth {
                language: "de".into(),
                id: "cancel".into()
            }
        );
    }

    // Scenario: a phrase and a shell text with the same English text, a
    // file given twice, and a shell text German words without its value.
    // Each is refused as within one kind: the platforms' files hold both
    // kinds, keyed by the text or the id, and an error names the file.
    #[test]
    fn the_checks_hold_across_the_two_kinds() {
        assert_eq!(
            error(&[
                ("en", Reach::Core, "cancel = Cancel\n"),
                ("en", Reach::Shell, "stop = Cancel\n")
            ]),
            CatalogError::SameEnglish {
                id: "stop".into(),
                other: "cancel".into()
            }
        );
        let twice = error(&[
            ("en", Reach::Shell, "cancel = Cancel\n"),
            ("en", Reach::Core, "saved = Saved\n"),
            ("en", Reach::Core, "lost = Lost\n"),
        ]);
        assert_eq!(
            twice,
            CatalogError::LanguageTwice {
                language: "en".into(),
                reach: Reach::Core
            }
        );
        assert_eq!(twice.to_string(), "en.core.ftl is given twice");
        let unused = error(&[
            ("en", Reach::Core, "day = Day { NUMBER($day) }\n"),
            ("en", Reach::Shell, ""),
            ("de", Reach::Core, "day = Tag\n"),
        ]);
        assert_eq!(
            unused,
            CatalogError::ArgumentUnused {
                language: "de".into(),
                reach: Reach::Core,
                id: "day".into(),
                argument: "day".into()
            }
        );
        assert_eq!(
            unused.to_string(),
            "de.core.ftl, `day`: the text does not use `$day`, the English one does"
        );
    }

    // Scenario: every way the files are no catalog is told with the file
    // and the message.
    #[test]
    fn faulty_files_are_refused() {
        let en = (
            "en",
            Reach::Shell,
            "cancel = Cancel\nday = Day { NUMBER($day) }\n",
        );
        let plural = (
            "en",
            Reach::Shell,
            "count = { $count ->\n    [one] { $count } book\n   *[other] { $count } books\n}\n",
        );
        assert_eq!(
            error(&[("de", Reach::Shell, "cancel = Abbrechen\n")]),
            CatalogError::NoEnglish
        );
        assert_eq!(
            error(&[en, ("de_CH", Reach::Shell, "")]),
            CatalogError::LanguageTag {
                language: "de_CH".into()
            }
        );
        assert_eq!(
            error(&[en, ("de", Reach::Shell, "cancel = Abbrechen\n\noops\n")]),
            CatalogError::Syntax {
                language: "de".into(),
                reach: Reach::Shell,
                line: 3,
                reason: "Expected a token starting with \"=\"".into()
            }
        );
        assert_eq!(
            error(&[en, ("de", Reach::Shell, "close = Schliessen\n")]),
            CatalogError::UnknownMessage {
                language: "de".into(),
                reach: Reach::Shell,
                id: "close".into()
            }
        );
        assert_eq!(
            error(&[
                en,
                ("de", Reach::Shell, "cancel = Abbrechen\ncancel = Abbruch\n")
            ]),
            CatalogError::MessageTwice {
                language: "de".into(),
                reach: Reach::Shell,
                id: "cancel".into()
            }
        );
        assert_eq!(
            error(&[en, ("de", Reach::Shell, "day = Tag { $number }\n")]),
            CatalogError::UnknownArgument {
                language: "de".into(),
                reach: Reach::Shell,
                id: "day".into(),
                argument: "number".into()
            }
        );
        assert_eq!(
            error(&[en, ("de", Reach::Shell, "day = Tag\n")]),
            CatalogError::ArgumentUnused {
                language: "de".into(),
                reach: Reach::Shell,
                id: "day".into(),
                argument: "day".into()
            }
        );
        assert_eq!(
            error(&[plural, ("de", Reach::Shell, "count = { $count } Bücher\n")]),
            CatalogError::ShapeDiffers {
                language: "de".into(),
                reach: Reach::Shell,
                id: "count".into(),
                english: "a choice on its number"
            }
        );
        assert_eq!(
            error(&[(
                "en",
                Reach::Shell,
                "count = { $count ->\n   *[one] one\n}\n"
            )]),
            CatalogError::NoOtherForm {
                language: "en".into(),
                reach: Reach::Shell,
                id: "count".into()
            }
        );
        assert_eq!(
            error(&[(
                "en",
                Reach::Shell,
                "count = { $count ->\n    [one] one\n   *[other] many\n}\n"
            )]),
            CatalogError::PluralNumberNotShown {
                reach: Reach::Shell,
                id: "count".into(),
                argument: "count".into()
            }
        );
        assert_eq!(
            error(&[("en", Reach::Shell, "cancel = Cancel\nstop = Cancel\n")]),
            CatalogError::SameEnglish {
                id: "stop".into(),
                other: "cancel".into()
            }
        );
        assert_eq!(
            error(&[("en", Reach::Shell, "default = Default\n")]),
            CatalogError::MessageId {
                language: "en".into(),
                reach: Reach::Shell,
                id: "default".into()
            }
        );
        assert_eq!(
            error(&[("en", Reach::Shell, "day = Day { $dayNumber }\n")]),
            CatalogError::ArgumentName {
                language: "en".into(),
                reach: Reach::Shell,
                id: "day".into(),
                argument: "dayNumber".into()
            }
        );
        assert!(matches!(
            error(&[("en", Reach::Shell, "day = Day { $day } { -brand }\n")]),
            CatalogError::Unsupported { .. }
        ));
        assert!(matches!(
            error(&[("en", Reach::Shell, "day = Day\n    .label = Day\n")]),
            CatalogError::Unsupported { .. }
        ));
    }
}
