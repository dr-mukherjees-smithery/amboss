//! A name refused: what of the app it names, which language – or which
//! language's generated code – does not take it and why, said alike
//! whatever it is ([`told`]).
//!
//! ```text
//! the name `reader` is taken by the generated Dart code and has to change: field `reader` of `Loan` (app_core/src/domain/loan.rs:12:5)
//!   flatc's Dart reader has a `reader` of its own
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use parse_rust_file_macro::parsing::places::{Place, Places};
use syn::ext::IdentExt as _;

use crate::crossing::{CallKind, CrossingType, Origin, Shape, UnionMember};
use crate::reach::pascal;
use crate::rust::unraw;
use crate::{Schema, SchemaError};

/// The generated enum of the views: a variant of it is a view.
const VIEW_KIND: &str = "ViewKind";

/// A language the shells' code is generated in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Language {
    Dart,
    Kotlin,
    Rust,
    Swift,
}

impl Language {
    pub(crate) const EVERY: [Language; 4] = [
        Language::Dart,
        Language::Kotlin,
        Language::Rust,
        Language::Swift,
    ];
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Language::Dart => "Dart",
            Language::Kotlin => "Kotlin",
            Language::Rust => "Rust",
            Language::Swift => "Swift",
        })
    }
}

/// What a language has against a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Against {
    /// It is the language's own: a keyword, a member every type of it has.
    Reserved,
    /// The code generated in it names something so.
    Taken,
    /// Whether the code generated in it names something so depends on what
    /// the app names beside it.
    MaybeTaken,
    /// The code generated in it cannot be given the name.
    Unspellable,
}

impl Against {
    /// The words of the languages `named`, which have it against a name.
    fn said(self, named: &BTreeSet<Language>) -> String {
        let named: Vec<String> = named.iter().map(Language::to_string).collect();
        let languages = match named.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, others)) => format!("{} and {last}", others.join(", ")),
            None => String::new(),
        };
        match self {
            Against::Reserved => format!("is reserved in {languages}"),
            Against::Taken => format!("is taken by the generated {languages} code"),
            Against::MaybeTaken => format!("may be taken by the generated {languages} code"),
            Against::Unspellable => format!("is no name in the generated {languages} code"),
        }
    }
}

/// What a name is of, as the app spells it: without a raw identifier's
/// `r#`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Subject {
    Struct(String),
    Enum(String),
    Newtype(String),
    Model(String),
    Variant {
        owner: String,
        name: String,
    },
    /// A field of a struct or of a variant.
    Field {
        owner: Box<Subject>,
        name: String,
    },
    Command {
        model: String,
        name: String,
    },
    Query {
        model: String,
        name: String,
    },
    View(String),
    ShellFn(String),
    /// A parameter of a command, a query, a view or a shell function.
    Parameter {
        of: Box<Subject>,
        name: String,
    },
    /// What no source of the app names: the schema's own, the generator's.
    Schemas(String),
}

impl Subject {
    /// What the schema type is of the app: the struct, the enum, the variant
    /// it maps, the call whose parameters or whose result it holds.
    pub(crate) fn of(crossing: &CrossingType) -> Subject {
        match &crossing.origin {
            Origin::Scanned { ident, .. } => {
                let name = ident.unraw().to_string();
                match crossing.shape {
                    Shape::Table(_) | Shape::Struct(_) => Subject::Struct(name),
                    Shape::Enum { .. } | Shape::Union(_) => Subject::Enum(name),
                }
            }
            Origin::Generated { ident } => Subject::Schemas(ident.unraw().to_string()),
            Origin::Variant { owner, variant } => Subject::Variant {
                owner: owner.unraw().to_string(),
                name: variant.unraw().to_string(),
            },
            Origin::Call {
                model,
                function,
                kind,
            } => Subject::call(model, function, *kind),
            Origin::QueryResult { model, function } => Subject::Query {
                model: model.unraw().to_string(),
                name: function.unraw().to_string(),
            },
            Origin::ViewArgs { view } => Subject::View(view.unraw().to_string()),
            Origin::ShellFnArgs { function } | Origin::ShellFnResult { function } => {
                Subject::ShellFn(function.unraw().to_string())
            }
            Origin::Helper => Subject::Schemas(crossing.name.clone()),
        }
    }

    /// What the schema type's name begins with: a variant's table with its
    /// enum.
    pub(crate) fn beginning(crossing: &CrossingType) -> Subject {
        match Subject::of(crossing) {
            Subject::Variant { owner, .. } => Subject::Enum(owner),
            other => other,
        }
    }

    pub(crate) fn call(model: &syn::Ident, function: &syn::Ident, kind: CallKind) -> Subject {
        let (model, name) = (model.unraw().to_string(), function.unraw().to_string());
        match kind {
            CallKind::Command => Subject::Command { model, name },
            CallKind::Query => Subject::Query { model, name },
        }
    }

    pub(crate) fn newtype(name: &str) -> Subject {
        Subject::Newtype(unraw(name).to_string())
    }

    pub(crate) fn shell_fn(function: &syn::Ident) -> Subject {
        Subject::ShellFn(function.unraw().to_string())
    }

    /// What the type is of the app whose name `named` takes: the schema's
    /// that a language names so.
    pub(crate) fn of_type(schema: &Schema, named: impl Fn(&str) -> bool) -> Option<Subject> {
        schema
            .types
            .iter()
            .find(|crossing| named(&crossing.name))
            .map(Subject::of)
    }

    /// The field `name` of the schema's table `table`.
    pub(crate) fn field_of(schema: &Schema, table: &str, name: &str) -> Subject {
        match schema.get(table) {
            Some(crossing) => Subject::field(crossing, name),
            None => Subject::Schemas(format!("{table}.{name}")),
        }
    }

    /// Whether the app names it, so that the app can rename it.
    fn is_apps(&self) -> bool {
        !matches!(self, Subject::Schemas(_))
    }

    /// The field `name` of the schema type: a struct's, a variant's, a
    /// call's parameter.
    pub(crate) fn field(crossing: &CrossingType, name: &str) -> Subject {
        let name = unraw(name).to_string();
        let of = Subject::of(crossing);
        match of {
            Subject::Struct(_) | Subject::Variant { .. } => Subject::Field {
                owner: Box::new(of),
                name,
            },
            Subject::Command { .. }
            | Subject::Query { .. }
            | Subject::View(_)
            | Subject::ShellFn(_) => Subject::Parameter {
                of: Box::new(of),
                name,
            },
            Subject::Schemas(own) => Subject::Schemas(format!("{own}.{name}")),
            other => other,
        }
    }

    /// The variant `name` of a fieldless enum – the view it is of, where the
    /// enum is the generated `ViewKind`.
    pub(crate) fn variant(schema: &Schema, crossing: &CrossingType, name: &str) -> Subject {
        let name = unraw(name);
        match Subject::of(crossing) {
            Subject::Schemas(own) if own == VIEW_KIND => schema
                .views
                .iter()
                .find(|view| pascal(&view.view.to_string()) == name)
                .map(|view| Subject::View(view.view.unraw().to_string()))
                .unwrap_or_else(|| Subject::Schemas(format!("{own}::{name}"))),
            Subject::Enum(owner) => Subject::Variant {
                owner,
                name: name.to_string(),
            },
            other => Subject::Schemas(format!("{}::{name}", other.name())),
        }
    }

    /// The member of a union: an enum's variant, a model's call – or the
    /// model, where the union is of the models.
    pub(crate) fn member(schema: &Schema, member: &UnionMember) -> Subject {
        let variant = member.variant.unraw().to_string();
        match schema.get(&member.table).map(Subject::of) {
            Some(Subject::Schemas(table)) if table.ends_with(&format!("_{variant}")) => {
                if table == format!("Event_{variant}") || table == format!("Query_{variant}") {
                    Subject::Model(variant)
                } else {
                    Subject::Schemas(table)
                }
            }
            Some(subject) => subject,
            None => Subject::Schemas(member.table.clone()),
        }
    }

    /// The name, as the app spells it.
    pub(crate) fn name(&self) -> &str {
        match self {
            Subject::Struct(name)
            | Subject::Enum(name)
            | Subject::Newtype(name)
            | Subject::Model(name)
            | Subject::View(name)
            | Subject::ShellFn(name)
            | Subject::Schemas(name)
            | Subject::Variant { name, .. }
            | Subject::Field { name, .. }
            | Subject::Command { name, .. }
            | Subject::Query { name, .. }
            | Subject::Parameter { name, .. } => name,
        }
    }

    /// Where the app's source names it.
    fn place<'p>(&self, places: &'p Places) -> Option<&'p Place> {
        match self {
            Subject::Struct(name)
            | Subject::Enum(name)
            | Subject::Newtype(name)
            | Subject::Model(name) => places.of_type(&[name]),
            Subject::Variant { owner, name } => places.of_type(&[owner, name]),
            Subject::Field { owner, name } => match &**owner {
                Subject::Variant {
                    owner,
                    name: variant,
                } => places.of_type(&[owner, variant, name]),
                other => places.of_type(&[other.name(), name]),
            },
            Subject::Command { model, name } | Subject::Query { model, name } => {
                places.of_method(&[model, name])
            }
            Subject::View(name) => places.of_view(&[name]),
            Subject::ShellFn(name) => places.of_shell_fn(&[name]),
            Subject::Parameter { of, name } => match &**of {
                Subject::Command {
                    model,
                    name: function,
                }
                | Subject::Query {
                    model,
                    name: function,
                } => places.of_method(&[model, function, name]),
                Subject::View(view) => places.of_view(&[view, name]),
                other => places.of_shell_fn(&[other.name(), name]),
            },
            Subject::Schemas(_) => None,
        }
    }

    /// The name and where the app's source names it, as a refusal of
    /// another's name does.
    fn beside(&self, places: Option<&Places>) -> String {
        match (self, places.and_then(|places| self.place(places))) {
            (Subject::Schemas(own), _) => format!("the schema's own `{own}`"),
            (_, Some(place)) => format!("{self} ({place})"),
            (_, None) => self.to_string(),
        }
    }
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Subject::Struct(name) => write!(f, "struct `{name}`"),
            Subject::Enum(name) => write!(f, "enum `{name}`"),
            Subject::Newtype(name) => write!(f, "newtype `{name}`"),
            Subject::Model(name) => write!(f, "model `{name}`"),
            Subject::Variant { owner, name } => write!(f, "variant `{name}` of `{owner}`"),
            Subject::Field { owner, name } => match &**owner {
                Subject::Variant {
                    owner,
                    name: variant,
                } => write!(f, "field `{name}` of `{owner}::{variant}`"),
                other => write!(f, "field `{name}` of `{}`", other.name()),
            },
            Subject::Command { model, name } => write!(f, "command `{name}` of `{model}`"),
            Subject::Query { model, name } => write!(f, "query `{name}` of `{model}`"),
            Subject::View(name) => write!(f, "view `{name}`"),
            Subject::ShellFn(name) => write!(f, "shell function `{name}`"),
            Subject::Parameter { of, name } => match &**of {
                Subject::Command {
                    model,
                    name: function,
                }
                | Subject::Query {
                    model,
                    name: function,
                } => write!(f, "parameter `{name}` of `{model}::{function}`"),
                other => write!(f, "parameter `{name}` of the {other}"),
            },
            Subject::Schemas(name) => write!(f, "the schema's own `{name}`"),
        }
    }
}

/// Why a language's code does not take a name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Refusal {
    pub(crate) subject: Subject,
    pub(crate) against: Against,
    pub(crate) language: Language,
    /// What else of the app the name clashes with.
    pub(crate) beside: Option<Subject>,
    pub(crate) why: String,
}

impl Refusal {
    /// The name is the language's own.
    pub(crate) fn reserved(subject: Subject, language: Language, why: impl Into<String>) -> Self {
        Self::new(subject, Against::Reserved, language, why)
    }

    /// The code generated in the language names something so.
    pub(crate) fn taken(subject: Subject, language: Language, why: impl Into<String>) -> Self {
        Self::new(subject, Against::Taken, language, why)
    }

    pub(crate) fn new(
        subject: Subject,
        against: Against,
        language: Language,
        why: impl Into<String>,
    ) -> Self {
        Self {
            subject,
            against,
            language,
            beside: None,
            why: why.into(),
        }
    }

    /// The same, for the other name the app gives beside it.
    pub(crate) fn beside(self, other: Subject) -> Self {
        Self {
            beside: Some(other),
            ..self
        }
    }
}

/// The refusals of the names the language's code names alike – each with
/// what it is of –, each of one named before it, why as `why` says of the
/// name they share.
pub(crate) fn alike(
    named: impl IntoIterator<Item = (String, Subject)>,
    language: Language,
    why: impl Fn(&str) -> String,
) -> Vec<Refusal> {
    let mut first: BTreeMap<String, Subject> = BTreeMap::new();
    let mut refused = Vec::new();
    for (name, subject) in named {
        match first.get(&name) {
            Some(known) if *known == subject => {}
            Some(known) => refused.extend(clash(known, &subject, &[language], &why(&name))),
            None => {
                first.insert(name, subject);
            }
        }
    }
    refused
}

/// The refusals of the two names that clash in the languages: of the second,
/// or of the one the app names.
pub(crate) fn clash(
    first: &Subject,
    second: &Subject,
    languages: &[Language],
    why: &str,
) -> Vec<Refusal> {
    let (refused, beside) = if second.is_apps() {
        (second, first)
    } else {
        (first, second)
    };
    languages
        .iter()
        .map(|language| Refusal::taken(refused.clone(), *language, why).beside(beside.clone()))
        .collect()
}

/// What the app is told of the refusals: a message per name, every language
/// and every reason in it, in the order of the places, then of the names.
pub(crate) fn told(refusals: Vec<Refusal>, places: Option<&Places>) -> Vec<String> {
    let mut by_subject: BTreeMap<Subject, Vec<Refusal>> = BTreeMap::new();
    for refusal in refusals {
        by_subject
            .entry(refusal.subject.clone())
            .or_default()
            .push(refusal);
    }
    let mut messages: Vec<(Option<Place>, String)> = by_subject
        .into_iter()
        .map(|(subject, refusals)| {
            let place = places.and_then(|places| subject.place(places)).cloned();
            let message = message(&subject, place.as_ref(), &refusals, places);
            (place, message)
        })
        .collect();
    messages.sort_by(|(place, message), (other, other_message)| {
        (place.is_none(), place, message).cmp(&(other.is_none(), other, other_message))
    });
    messages.into_iter().map(|(_, message)| message).collect()
}

fn message(
    subject: &Subject,
    place: Option<&Place>,
    refusals: &[Refusal],
    places: Option<&Places>,
) -> String {
    let mut against: BTreeMap<Against, BTreeSet<Language>> = BTreeMap::new();
    let mut reasons: BTreeSet<String> = BTreeSet::new();
    for refusal in refusals {
        against
            .entry(refusal.against)
            .or_default()
            .insert(refusal.language);
        reasons.insert(match &refusal.beside {
            Some(other) => format!("clashes with {}: {}", other.beside(places), refusal.why),
            None => refusal.why.clone(),
        });
    }
    let certain: BTreeSet<Language> = against
        .iter()
        .filter(|(against, _)| **against != Against::MaybeTaken)
        .flat_map(|(_, languages)| languages.clone())
        .collect();
    if let Some(languages) = against.get_mut(&Against::MaybeTaken) {
        languages.retain(|language| !certain.contains(language));
    }
    against.retain(|_, languages| !languages.is_empty());
    let said: Vec<String> = against
        .iter()
        .map(|(against, languages)| against.said(languages))
        .collect();
    let mut message = format!(
        "the name `{}` {} and has to change: {subject}",
        subject.name(),
        said.join(", ")
    );
    if let Some(place) = place {
        message.push_str(&format!(" ({place})"));
    }
    for reason in reasons {
        message.push_str(&format!("\n  {reason}"));
    }
    message
}

/// The error of the problems and the refusals, where there is one: the
/// refusals with the app's places, where they are known.
pub(crate) fn refuse(
    mut problems: Vec<String>,
    refusals: Vec<Refusal>,
    places: Option<&Places>,
) -> Result<(), SchemaError> {
    if problems.is_empty() && refusals.is_empty() {
        return Ok(());
    }
    problems.sort();
    problems.dedup();
    Err(SchemaError {
        names: told(refusals, places),
        problems,
    })
}

/// What a layer wrote, where it refused no name and met no problem. A schema
/// that was built or merged holds no name a layer refuses
/// ([`crate::refused_names`] asks each): the refusals told here are of one
/// put together by hand, whose names nothing has asked.
pub(crate) fn written(
    out: String,
    problems: Vec<String>,
    refusals: Vec<Refusal>,
) -> Result<String, SchemaError> {
    refuse(problems, refusals, None).map(|()| out)
}
