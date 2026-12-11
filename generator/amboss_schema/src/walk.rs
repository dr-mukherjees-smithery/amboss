//! The walk every typed layer takes over the schema, whatever its
//! language: which helper tables it folds into the values holding them and
//! which unions a table is a member of (what it reads), and what a shell
//! sends – its calls by model with their tags, the views' arguments, the
//! open message and the views named at the open, the shell functions'
//! arguments, and the tables, unions
//! and helper tables their values reach. Each layer
//! names and writes what the walk finds in its own language (`dart`,
//! `kotlin`).

use std::collections::{BTreeMap, BTreeSet};

use quote::ToTokens;

use crate::crossing::{
    CallKind, CrossingType, Field, FlatType, Origin, Shape, StructLayout, UnionMember,
};
use crate::mapping::{Mapped, UNIT};
use crate::{EVENT_MESSAGE, OPEN_MESSAGE, OPEN_VIEWS, QUERY_MESSAGE, Schema, ShellFnTables};

/// What a typed layer reads: a type per schema type, but for the helper
/// tables folded into the values holding them (an `Option`'s wrapper, an
/// entry, a tuple, `Unit`) – a view's root is never folded.
pub(crate) struct Reading<'s> {
    /// The helper tables folded into the values holding them.
    pub(crate) folded: BTreeSet<&'s str>,
    /// The unions each table is a member of.
    pub(crate) member_of: BTreeMap<&'s str, Vec<&'s str>>,
}

impl<'s> Reading<'s> {
    pub(crate) fn of(schema: &'s Schema) -> Self {
        let mut folded = BTreeSet::new();
        let mut member_of: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for crossing in &schema.types {
            match &crossing.shape {
                Shape::Table(fields) => {
                    for field in fields {
                        fold(&field.mapped, &mut folded);
                    }
                }
                Shape::Union(members) => {
                    for member in members {
                        member_of
                            .entry(member.table.as_str())
                            .or_default()
                            .push(crossing.name.as_str());
                    }
                }
                Shape::Enum { .. } | Shape::Struct(_) => {}
            }
        }
        for view in &schema.views {
            folded.remove(view.table.as_str());
        }
        Self { folded, member_of }
    }
}

/// The helper tables a value of the mapping is read through.
fn fold<'m>(mapped: &'m Mapped, folded: &mut BTreeSet<&'m str>) {
    match mapped {
        Mapped::Option { inner, wrapper } => {
            if let Some(wrapper) = wrapper {
                folded.insert(wrapper);
            }
            fold(inner, folded);
        }
        Mapped::Seq { inner, entry, .. } => {
            if let Some(entry) = entry {
                folded.insert(entry);
            }
            fold(inner, folded);
        }
        Mapped::Map {
            key, value, entry, ..
        } => {
            folded.insert(entry);
            fold(key, folded);
            fold(value, folded);
        }
        Mapped::Tuple { name, items } => {
            folded.insert(name);
            for item in items {
                fold(item, folded);
            }
        }
        Mapped::Unit => {
            folded.insert(UNIT);
        }
        Mapped::Newtype { inner, .. } | Mapped::Indirect { inner, .. } => fold(inner, folded),
        Mapped::Scalar { .. }
        | Mapped::Enum { .. }
        | Mapped::Text(_)
        | Mapped::Bytes(_)
        | Mapped::Uuid
        | Mapped::Table { .. }
        | Mapped::Struct { .. }
        | Mapped::Union { .. }
        | Mapped::Worded { .. }
        | Mapped::Absent => {}
    }
}

/// A shell's call: its function, its table and the tags that select it.
pub(crate) struct Call<'s> {
    pub(crate) function: String,
    pub(crate) table: &'s CrossingType,
    pub(crate) fields: &'s [Field],
    /// The call's member of its model's union, from 1.
    pub(crate) call_tag: usize,
    /// The model's member of the message's union, from 1.
    pub(crate) model_tag: usize,
}

/// The calls of one model of one kind.
pub(crate) struct ModelCalls<'s> {
    pub(crate) model: String,
    pub(crate) calls: Vec<Call<'s>>,
}

/// What a shell sends: its commands and queries by model, the arguments
/// of the views it pulls with arguments, what it opens the app with, and
/// the shell functions it calls, and what their values reach.
pub(crate) struct Sent<'s> {
    pub(crate) commands: Vec<ModelCalls<'s>>,
    pub(crate) queries: Vec<ModelCalls<'s>>,
    /// Each view pulled with arguments, with the fields of its
    /// `ViewArgs_<View>`.
    pub(crate) view_args: Vec<(&'s syn::Ident, &'s [Field])>,
    /// The fields of `OpenMessage` – its one field `open` –, for an app
    /// with an open message.
    pub(crate) open: Option<&'s [Field]>,
    /// The fields of `OpenViews` – its one field `views` –: the views a
    /// shell names at its open.
    pub(crate) open_views: Option<&'s [Field]>,
    /// Each shell function, with the fields of its
    /// `ShellFnArgs_<Function>` – none for a function without parameters.
    pub(crate) shell_fns: Vec<(&'s ShellFnTables, &'s [Field])>,
    /// The tables a shell builds a value of, by name.
    pub(crate) tables: BTreeSet<String>,
    /// The structs a shell writes a value of, by name.
    pub(crate) structs: BTreeSet<String>,
    /// The unions a shell builds a value of, by name.
    pub(crate) unions: BTreeSet<String>,
    /// The union each member table a shell builds is a member of.
    pub(crate) member_of: BTreeMap<String, String>,
    /// The helper tables written through a function of their own.
    pub(crate) helpers: BTreeSet<String>,
}

impl<'s> Sent<'s> {
    /// What the schema's calls and views' arguments send; a message of
    /// another layout than the generator's, or a table the schema lacks, a
    /// problem.
    pub(crate) fn of(schema: &'s Schema, problems: &mut Vec<String>) -> Self {
        let mut sent = Self {
            commands: model_calls(schema, EVENT_MESSAGE, "Event", CallKind::Command, problems),
            queries: model_calls(schema, QUERY_MESSAGE, "Query", CallKind::Query, problems),
            view_args: schema
                .types
                .iter()
                .filter_map(|crossing| match (&crossing.origin, &crossing.shape) {
                    (Origin::ViewArgs { view }, Shape::Table(fields)) => {
                        Some((view, fields.as_slice()))
                    }
                    _ => None,
                })
                .collect(),
            open: schema
                .get(OPEN_MESSAGE)
                .map(|_| fields_of(schema, OPEN_MESSAGE, problems)),
            open_views: schema
                .get(OPEN_VIEWS)
                .map(|_| fields_of(schema, OPEN_VIEWS, problems)),
            shell_fns: schema
                .shell_fns
                .iter()
                .map(|shell_fn| {
                    let fields: &[Field] = match &shell_fn.args {
                        Some(args) => fields_of(schema, args, problems),
                        None => &[],
                    };
                    (shell_fn, fields)
                })
                .collect(),
            tables: BTreeSet::new(),
            structs: BTreeSet::new(),
            unions: BTreeSet::new(),
            member_of: BTreeMap::new(),
            helpers: BTreeSet::new(),
        };
        let reached: Vec<&'s Field> = sent
            .commands
            .iter()
            .chain(&sent.queries)
            .flat_map(|model| &model.calls)
            .flat_map(|call| call.fields)
            .chain(sent.view_args.iter().flat_map(|(_, fields)| fields.iter()))
            .chain(sent.open.into_iter().flatten())
            .chain(sent.open_views.into_iter().flatten())
            .chain(sent.shell_fns.iter().flat_map(|(_, fields)| fields.iter()))
            .collect();
        for field in reached {
            sent.visit(schema, &field.mapped, problems);
        }
        sent
    }

    /// Whether a shell sends nothing: no call, no view with arguments, no
    /// open message, no views named at the open and no shell function.
    pub(crate) fn is_empty(&self) -> bool {
        self.commands.is_empty()
            && self.queries.is_empty()
            && self.view_args.is_empty()
            && self.open.is_none()
            && self.open_views.is_none()
            && self.shell_fns.is_empty()
    }

    /// Notes what a value of the mapping reaches: the tables and unions a
    /// shell builds, the helper tables written through a function.
    fn visit(&mut self, schema: &'s Schema, mapped: &Mapped, problems: &mut Vec<String>) {
        match mapped {
            Mapped::Table { ident } => {
                let name = ident.to_string();
                if self.tables.insert(name.clone()) {
                    self.visit_fields(schema, &name, problems);
                }
            }
            Mapped::Struct { ident } => {
                let name = ident.to_string();
                if !self.structs.insert(name.clone()) {
                    return;
                }
                if let Some(layout) = struct_layout(schema, &name) {
                    for field in &layout.fields {
                        self.visit(schema, &field.mapped, problems);
                    }
                } else {
                    problems.push(format!(
                        "the schema holds no struct `{name}` the typed layers send"
                    ));
                }
            }
            Mapped::Union { ident } | Mapped::Worded { phrase: ident, .. } => {
                let name = ident.to_string();
                if !self.unions.insert(name.clone()) {
                    return;
                }
                for member in members(schema, &name).unwrap_or_default() {
                    self.member_of.insert(member.table.clone(), name.clone());
                    if self.tables.insert(member.table.clone()) {
                        self.visit_fields(schema, &member.table, problems);
                    }
                }
            }
            Mapped::Newtype { inner, .. } | Mapped::Indirect { inner, .. } => {
                self.visit(schema, inner, problems);
            }
            Mapped::Option { inner, wrapper } => match wrapper {
                Some(wrapper) => self.visit_helper(schema, wrapper, problems),
                None => self.visit(schema, inner, problems),
            },
            Mapped::Seq { inner, entry, .. } => match entry {
                Some(entry) => self.visit_helper(schema, entry, problems),
                None => self.visit(schema, inner, problems),
            },
            Mapped::Map { entry, .. } => self.visit_helper(schema, entry, problems),
            Mapped::Tuple { name, .. } => self.visit_helper(schema, name, problems),
            Mapped::Unit => self.visit_helper(schema, UNIT, problems),
            Mapped::Scalar { .. }
            | Mapped::Enum { .. }
            | Mapped::Text(_)
            | Mapped::Bytes(_)
            | Mapped::Uuid
            | Mapped::Absent => {}
        }
    }

    fn visit_helper(&mut self, schema: &'s Schema, name: &str, problems: &mut Vec<String>) {
        if self.helpers.insert(name.to_string()) {
            self.visit_fields(schema, name, problems);
        }
    }

    fn visit_fields(&mut self, schema: &'s Schema, table: &str, problems: &mut Vec<String>) {
        for field in fields_of(schema, table, problems) {
            self.visit(schema, &field.mapped, problems);
        }
    }
}

/// The calls of one kind, by model, with their tags: the message's union
/// of a table per model, each holding the model's union of a table per
/// call. A message of another layout is a problem.
fn model_calls<'s>(
    schema: &'s Schema,
    message: &str,
    word: &str,
    kind: CallKind,
    problems: &mut Vec<String>,
) -> Vec<ModelCalls<'s>> {
    let Some(root) = schema.get(message) else {
        return Vec::new();
    };
    let Some(models) = union_field(root).and_then(|union| members(schema, union)) else {
        problems.push(format!(
            "`{message}` is no table of one union `{word}`: the typed layers cannot send it"
        ));
        return Vec::new();
    };
    let mut found = Vec::new();
    for (model_index, model) in models.iter().enumerate() {
        let Some(calls) = schema
            .get(&model.table)
            .and_then(union_field)
            .and_then(|union| members(schema, union))
        else {
            problems.push(format!(
                "`{}` is no table of one union: the typed layers cannot send it",
                model.table
            ));
            continue;
        };
        let calls = calls
            .iter()
            .enumerate()
            .filter_map(|(call_index, member)| {
                let table = schema.get(&member.table)?;
                match (&table.origin, &table.shape) {
                    (
                        Origin::Call {
                            function,
                            kind: call_kind,
                            ..
                        },
                        Shape::Table(fields),
                    ) if *call_kind == kind => Some(Call {
                        function: function.to_string(),
                        table,
                        fields,
                        call_tag: call_index + 1,
                        model_tag: model_index + 1,
                    }),
                    _ => None,
                }
            })
            .collect();
        found.push(ModelCalls {
            model: model.variant.to_string(),
            calls,
        });
    }
    found
}

/// The union a table of one union field at slot 0 holds.
fn union_field(table: &CrossingType) -> Option<&str> {
    match &table.shape {
        Shape::Table(fields) => match fields.as_slice() {
            [field] if field.slot == 0 => match &field.flat {
                FlatType::Union(union) => Some(union.as_str()),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// The fields of the schema's table `name`; a missing one is a problem.
pub(crate) fn fields_of<'s>(
    schema: &'s Schema,
    name: &str,
    problems: &mut Vec<String>,
) -> &'s [Field] {
    match schema.get(name).map(|crossing| &crossing.shape) {
        Some(Shape::Table(fields)) => fields,
        _ => {
            problems.push(format!(
                "the schema holds no table `{name}` the typed layers send"
            ));
            &[]
        }
    }
}

/// The layout of the schema's struct `name`.
pub(crate) fn struct_layout<'s>(schema: &'s Schema, name: &str) -> Option<&'s StructLayout> {
    match &schema.get(name)?.shape {
        Shape::Struct(layout) => Some(layout),
        _ => None,
    }
}

/// The members of the schema's union `name`.
pub(crate) fn members(schema: &Schema, name: &str) -> Option<Vec<UnionMember>> {
    match &schema.get(name)?.shape {
        Shape::Union(members) => Some(members.clone()),
        _ => None,
    }
}

/// A newtype's and a pointer's value is its inner one's: the mapping seen
/// through, `value` unwrapped to the representation – `.value` in the Dart
/// and the Kotlin layer.
pub(crate) fn seen_through(mapped: &Mapped, value: String) -> (&Mapped, String) {
    seen_through_as(mapped, value, "value")
}

/// [`seen_through`], a newtype's content named `content` (Swift's
/// `RawRepresentable` holds it as `rawValue`).
pub(crate) fn seen_through_as<'m>(
    mapped: &'m Mapped,
    value: String,
    content: &str,
) -> (&'m Mapped, String) {
    match mapped {
        Mapped::Newtype { inner, .. } => {
            seen_through_as(inner, format!("{value}.{content}"), content)
        }
        Mapped::Indirect { inner, .. } => seen_through_as(inner, value, content),
        _ => (mapped, value),
    }
}

/// The slots a field takes: two for a union (its type, its value).
pub(crate) fn slots(flat: &FlatType) -> u16 {
    match flat {
        FlatType::Union(_) => 2,
        _ => 1,
    }
}

/// The slots a table of `fields` takes: one past its last field's.
pub(crate) fn table_slots(fields: &[Field]) -> u16 {
    fields
        .iter()
        .map(|field| field.slot + slots(&field.flat))
        .max()
        .unwrap_or(0)
}

/// A fresh name for a generated variable: `<prefix><n>` – one counter per
/// function or field, so the same schema writes the same names.
pub(crate) fn next_var(prefix: &str, vars: &mut usize) -> String {
    let name = format!("{prefix}{vars}");
    *vars += 1;
    name
}

/// The Rust a type of a typed layer stands for, as its doc comment says
/// it: `` `crate::shelf::Book`. ``, `` `Cover::Painted`. ``, ….
pub(crate) fn origin_doc(origin: &Origin) -> String {
    match origin {
        Origin::Scanned { ident, module } => format!(
            "`{}::{ident}`.",
            module.to_token_stream().to_string().replace(' ', "")
        ),
        Origin::Generated { ident } => format!("The generated `{ident}`."),
        Origin::Variant { owner, variant } => format!("`{owner}::{variant}`."),
        Origin::Call {
            model, function, ..
        } => format!("The parameters of `{model}::{function}`."),
        Origin::QueryResult { model, function } => format!("What `{model}::{function}` returns."),
        Origin::ViewArgs { view } => format!("The arguments the view `{view}` is pulled with."),
        Origin::ShellFnArgs { function } => {
            format!("The arguments the shell function `{function}` is called with.")
        }
        Origin::ShellFnResult { function } => {
            format!("What the shell function `{function}` returns.")
        }
        Origin::Helper => "A table of the schema's own.".to_string(),
    }
}
