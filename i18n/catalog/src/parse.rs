//! Reading the Fluent files into a [`Catalog`].
//!
//! The subset read: a message is a text with arguments (`{ $name }`,
//! `{ NUMBER($name) }`, a quoted literal `{"…"}`), or ONE choice on a
//! number (`{ $count -> [one] … *[other] … }`) with such texts inside.
//! English decides each argument's kind: a number where it is chosen on or
//! written `NUMBER($name)`, else a text.

use std::collections::{BTreeMap, BTreeSet};

use fluent_syntax::ast::{
    Entry, Expression, InlineExpression, Pattern, PatternElement, Variant, VariantKey,
};
use fluent_syntax::parser::parse;
use fluent_syntax::unicode::unescape_unicode_to_string;

use crate::catalog::{
    Argument, ArgumentKind, Catalog, CatalogError, ENGLISH, Message, Part, PluralCategory, Wording,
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
    /// The catalog of the files given as `(language tag, Fluent source)`.
    ///
    /// # Errors
    /// Without an English file; when a file is not Fluent or leaves the
    /// supported subset; when a language holds a message English lacks, or
    /// words one with other arguments or another shape than English.
    pub fn parse(files: &[(&str, &str)]) -> Result<Catalog, CatalogError> {
        let mut sources = BTreeMap::new();
        for (language, source) in files {
            if !is_language_tag(language) {
                return Err(CatalogError::LanguageTag {
                    language: (*language).to_string(),
                });
            }
            if sources.insert(*language, *source).is_some() {
                return Err(CatalogError::LanguageTwice {
                    language: (*language).to_string(),
                });
            }
        }
        let english = sources.remove(ENGLISH).ok_or(CatalogError::NoEnglish)?;
        let mut messages = english_messages(english)?;
        for (language, source) in &sources {
            for (id, pattern) in patterns(language, source)? {
                let message = messages
                    .iter_mut()
                    .find(|message| message.id == id)
                    .ok_or_else(|| CatalogError::UnknownMessage {
                        language: (*language).to_string(),
                        id: id.to_string(),
                    })?;
                let wording = Reader { language, id }.translation(&pattern, message)?;
                if message
                    .translations
                    .insert((*language).to_string(), wording)
                    .is_some()
                {
                    return Err(CatalogError::MessageTwice {
                        language: (*language).to_string(),
                        id: id.to_string(),
                    });
                }
            }
        }
        Ok(Catalog {
            messages,
            languages: sources
                .keys()
                .map(|language| (*language).to_string())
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

fn english_messages(source: &str) -> Result<Vec<Message>, CatalogError> {
    let mut messages: Vec<Message> = Vec::new();
    let mut texts: BTreeMap<String, String> = BTreeMap::new();
    for (id, pattern) in patterns(ENGLISH, source)? {
        let reader = Reader {
            language: ENGLISH,
            id,
        };
        if !is_message_id(id) {
            return Err(reader.error_id());
        }
        if messages.iter().any(|message| message.id == id) {
            return Err(CatalogError::MessageTwice {
                language: ENGLISH.to_string(),
                id: id.to_string(),
            });
        }
        let message = reader.english(&pattern)?;
        if let Some(other) = texts.insert(english_key(&message), id.to_string()) {
            return Err(CatalogError::SameEnglish {
                id: id.to_string(),
                other,
            });
        }
        messages.push(message);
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

/// A file's messages as `(id, pattern)`, in the file's order.
fn patterns<'s>(
    language: &str,
    source: &'s str,
) -> Result<Vec<(&'s str, Pattern<&'s str>)>, CatalogError> {
    let resource = parse(source).map_err(|(_, errors)| {
        let (position, reason) = errors
            .first()
            .map_or((0, "unreadable".to_string()), |error| {
                (error.pos.start, error.kind.to_string())
            });
        CatalogError::Syntax {
            language: language.to_string(),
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
                id: term.id.name.to_string(),
                what: "a term".to_string(),
            })),
            Entry::Junk { content } => Some(Err(CatalogError::Syntax {
                language: language.to_string(),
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
    id: &'a str,
}

impl Reader<'_> {
    fn unsupported(&self, what: &str) -> CatalogError {
        CatalogError::Unsupported {
            language: self.language.to_string(),
            id: self.id.to_string(),
            what: what.to_string(),
        }
    }

    fn error_id(&self) -> CatalogError {
        CatalogError::MessageId {
            language: self.language.to_string(),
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
                id: self.id.to_string(),
                argument: argument.name.clone(),
            });
        }
        let english = self.wording(pattern, &arguments)?;
        if let Wording::Plural { on, .. } = &english
            && !english.general().contains(&Part::Argument(*on))
        {
            return Err(CatalogError::PluralNumberNotShown {
                id: self.id.to_string(),
                argument: arguments
                    .get(*on)
                    .map(|argument| argument.name.clone())
                    .unwrap_or_default(),
            });
        }
        Ok(Message {
            id: self.id.to_string(),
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

    fn catalog(files: &[(&str, &str)]) -> Catalog {
        Catalog::parse(files).expect("a catalog")
    }

    fn error(files: &[(&str, &str)]) -> CatalogError {
        Catalog::parse(files).expect_err("no catalog")
    }

    // Scenario: a text without arguments is its id and its text; the
    // languages are the files beside English.
    #[test]
    fn a_plain_text_is_read() {
        let catalog = catalog(&[("en", "cancel = Cancel\n"), ("de", "cancel = Abbrechen\n")]);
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
            ("en", "task-on = Task { $title }, day { NUMBER($day) }\n"),
            ("ja", "task-on = { $day }日のタスク「{ $title }」\n"),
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
        let catalog = catalog(&[("en", english), ("ja", japanese)]);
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
            ("en", "cancel = Cancel\ndone = Done\n"),
            ("de", "done = Fertig\n"),
            ("fr", "cancel = Annuler\ndone = OK\n"),
        ]);
        assert_eq!(catalog.missing(), vec![("de", "cancel")]);
    }

    // Scenario: every way the files are no catalog is told with the file
    // and the message.
    #[test]
    fn faulty_files_are_refused() {
        let en = ("en", "cancel = Cancel\nday = Day { NUMBER($day) }\n");
        let plural = (
            "en",
            "count = { $count ->\n    [one] { $count } book\n   *[other] { $count } books\n}\n",
        );
        assert_eq!(
            error(&[("de", "cancel = Abbrechen\n")]),
            CatalogError::NoEnglish
        );
        assert_eq!(
            error(&[en, ("de_CH", "")]),
            CatalogError::LanguageTag {
                language: "de_CH".into()
            }
        );
        assert_eq!(
            error(&[en, ("de", "cancel = Abbrechen\n\noops\n")]),
            CatalogError::Syntax {
                language: "de".into(),
                line: 3,
                reason: "Expected a token starting with \"=\"".into()
            }
        );
        assert_eq!(
            error(&[en, ("de", "close = Schliessen\n")]),
            CatalogError::UnknownMessage {
                language: "de".into(),
                id: "close".into()
            }
        );
        assert_eq!(
            error(&[en, ("de", "cancel = Abbrechen\ncancel = Abbruch\n")]),
            CatalogError::MessageTwice {
                language: "de".into(),
                id: "cancel".into()
            }
        );
        assert_eq!(
            error(&[en, ("de", "day = Tag { $number }\n")]),
            CatalogError::UnknownArgument {
                language: "de".into(),
                id: "day".into(),
                argument: "number".into()
            }
        );
        assert_eq!(
            error(&[en, ("de", "day = Tag\n")]),
            CatalogError::ArgumentUnused {
                language: "de".into(),
                id: "day".into(),
                argument: "day".into()
            }
        );
        assert_eq!(
            error(&[plural, ("de", "count = { $count } Bücher\n")]),
            CatalogError::ShapeDiffers {
                language: "de".into(),
                id: "count".into(),
                english: "a choice on its number"
            }
        );
        assert_eq!(
            error(&[("en", "count = { $count ->\n   *[one] one\n}\n")]),
            CatalogError::NoOtherForm {
                language: "en".into(),
                id: "count".into()
            }
        );
        assert_eq!(
            error(&[(
                "en",
                "count = { $count ->\n    [one] one\n   *[other] many\n}\n"
            )]),
            CatalogError::PluralNumberNotShown {
                id: "count".into(),
                argument: "count".into()
            }
        );
        assert_eq!(
            error(&[("en", "cancel = Cancel\nstop = Cancel\n")]),
            CatalogError::SameEnglish {
                id: "stop".into(),
                other: "cancel".into()
            }
        );
        assert_eq!(
            error(&[("en", "default = Default\n")]),
            CatalogError::MessageId {
                language: "en".into(),
                id: "default".into()
            }
        );
        assert_eq!(
            error(&[("en", "day = Day { $dayNumber }\n")]),
            CatalogError::ArgumentName {
                language: "en".into(),
                id: "day".into(),
                argument: "dayNumber".into()
            }
        );
        assert!(matches!(
            error(&[("en", "day = Day { $day } { -brand }\n")]),
            CatalogError::Unsupported { .. }
        ));
        assert!(matches!(
            error(&[("en", "day = Day\n    .label = Day\n")]),
            CatalogError::Unsupported { .. }
        ));
    }
}
