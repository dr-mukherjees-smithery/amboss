//! Reachability: from the roots, every type a root's fields name, theirs in
//! turn – each mapped once, by the function of its shape.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use generate_sql_schema_macro::TypeRegistry;
use parse_rust_file_macro::parsing::scan_crate::is_marked;
use syn::ext::IdentExt;
use syn::{Fields, Item, ItemEnum, ItemStruct, Type};

use crate::crossing::{
    CallKind, CrossingType, Field, FlatType, Origin, Shape, StructField, StructLayout, UnionMember,
};
use crate::dart::dart_type;
use crate::flatc_names::{camel_to_snake, to_camel_case};
use crate::kotlin::kotlin_type;
use crate::mapping::{
    Indirection, MapKind, Mapped, PHRASE_UNION, Scalar, Seq, Text, UNIT, scalar_of, type_arguments,
    type_text,
};
use crate::refusal::{Against, Language, Refusal, Subject, clash, refuse};
use crate::refused_names::refused_names;
use crate::swift::flatc_swift_type;
use crate::{
    AnswerRoot, CallRoot, ModelRoots, Roots, Schema, SchemaError, ShellFnRoot, ShellFnTables,
    ViewRoot,
};

/// The mark of a type that crosses as its phrase, by its last segment
/// (`#[amboss::worded]`).
pub const WORDED: &str = "worded";

/// The mark of a type whose values are never printed, by its last segment
/// (`#[amboss::withheld]`).
pub const WITHHELD: &str = "withheld";

/// The most variants a union holds: its type tag is a `ubyte`, 0 is "none".
const MOST_UNION_MEMBERS: usize = 255;

/// The most bytes a struct of fixed-size fields takes and is still a
/// `struct`: a larger one stays a table. A struct sits inline in the
/// table holding it, whose inline part FlatBuffers bounds at 64 KiB (its
/// vtable's offsets are 16 bits); a value type is far smaller.
pub const MOST_STRUCT_BYTES: usize = 256;

/// The bytes a fixed-size value takes, and its alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fixed {
    size: usize,
    align: usize,
}

impl Fixed {
    fn of(scalar: Scalar) -> Self {
        Self {
            size: scalar.size(),
            align: scalar.size(),
        }
    }
}

/// `offset` up to the next multiple of `align`.
fn align_up(offset: usize, align: usize) -> usize {
    offset.div_ceil(align) * align
}

/// Where a type is found: the generator's own items first, then the scan
/// and the contracts.
enum Found<'a> {
    Struct(&'a ItemStruct, Origin),
    Enum(&'a ItemEnum, Origin),
}

pub(crate) struct Mapper<'a> {
    registry: &'a TypeRegistry,
    generated: BTreeMap<String, &'a Item>,
    /// The named types reached, waiting to be mapped.
    queue: VecDeque<String>,
    queued: BTreeSet<String>,
    /// Every schema type, by name.
    types: BTreeMap<String, CrossingType>,
    /// The types reached that are marked `#[amboss::withheld]`.
    withheld: BTreeSet<String>,
    /// The newtypes being mapped, against a newtype holding itself.
    newtypes: Vec<String>,
    problems: Vec<String>,
    refused: Vec<Refusal>,
}

impl<'a> Mapper<'a> {
    pub(crate) fn new(registry: &'a TypeRegistry, generated: &'a [Item]) -> Self {
        let generated = generated
            .iter()
            .filter_map(|item| match item {
                Item::Struct(item_struct) => Some((item_struct.ident.to_string(), item)),
                Item::Enum(item_enum) => Some((item_enum.ident.to_string(), item)),
                _ => None,
            })
            .collect();
        Self {
            registry,
            generated,
            queue: VecDeque::new(),
            queued: BTreeSet::new(),
            types: BTreeMap::new(),
            withheld: BTreeSet::new(),
            newtypes: Vec::new(),
            problems: Vec::new(),
            refused: Vec::new(),
        }
    }

    /// The schema of the roots; the names of it nothing a shell compiles
    /// takes are refused where `named`, which a part of a schema that is not
    /// refused need not ask.
    pub(crate) fn reach(mut self, roots: &Roots, named: bool) -> Result<Schema, SchemaError> {
        for view in &roots.views {
            self.view_args(view);
        }
        let views = roots
            .views
            .iter()
            .filter_map(|view| self.view(view))
            .collect();
        self.calls(&roots.models, CallKind::Command);
        self.calls(&roots.models, CallKind::Query);
        self.query_results(&roots.models);
        for tipe in &roots.types {
            let at = format!("the root `{}`", type_text(tipe));
            self.map(tipe, &at);
        }
        if let Some(error) = &roots.error {
            self.error_message(error);
        }
        if let Some(open) = &roots.open {
            self.message(OPEN_MESSAGE, "open", open);
        }
        if roots.open_views {
            self.message(OPEN_VIEWS, "views", &syn::parse_quote!(Vec<OpenView>));
        }
        if let Some(answer) = &roots.answer {
            self.answer(answer);
        }
        let shell_fns = self.shell_fns(&roots.shell_fns);
        self.drain();
        self.check_worded(roots);
        if let Some(ambiguity) = self.registry.ambiguity() {
            self.problems.push(ambiguity.to_string());
        }
        let schema = Schema {
            types: self.types.into_values().collect(),
            views,
            shell_fns,
            withheld: self.withheld,
        };
        let mut refused = self.refused;
        if named {
            refused.extend(name_clashes(&schema.types));
            refused.extend(refused_names(&schema));
        }
        let places = (!refused.is_empty()).then(|| self.registry.places());
        refuse(self.problems, refused, places.as_ref())?;
        Ok(schema)
    }

    /// The shell functions' tables: `ShellFnArgs_<Function>` of the
    /// parameters – none for a function without –, and
    /// `ShellFnResult_<Function> { value }` of what it returns. A
    /// function's kind is its place in `roots`; more than a `u16` counts
    /// are a problem.
    fn shell_fns(&mut self, roots: &[ShellFnRoot]) -> Vec<ShellFnTables> {
        if roots.len() > usize::from(u16::MAX) {
            self.problems.push(format!(
                "{} shell functions: a shell names one by a `u16`",
                roots.len()
            ));
        }
        roots
            .iter()
            .enumerate()
            .map(|(kind, root)| {
                let function = root.name.unraw();
                let at = format!("the shell function `{function}`");
                let args = root
                    .params
                    .as_ref()
                    .filter(|params| !params.is_empty())
                    .map(|params| {
                        let fields = self.params(params, &at);
                        let name = crate::shell_fn_args_table(&root.name);
                        self.define(CrossingType {
                            name: name.clone(),
                            origin: Origin::ShellFnArgs {
                                function: function.clone(),
                            },
                            shape: Shape::Table(fields),
                        });
                        name
                    });
                let result = crate::shell_fn_result_table(&root.name);
                let returns = root.returns.as_ref().and_then(|returns| {
                    let mapped = self.map(returns, &format!("the result of {at}"))?;
                    let fields = match mapped.flat() {
                        Some(_) => vec![new_field("value", None, mapped.clone(), 0)],
                        None => Vec::new(),
                    };
                    let valued = !fields.is_empty();
                    self.define(CrossingType {
                        name: result.clone(),
                        origin: Origin::ShellFnResult {
                            function: function.clone(),
                        },
                        shape: Shape::Table(fields),
                    });
                    valued.then_some(mapped)
                });
                ShellFnTables {
                    function,
                    kind: u16::try_from(kind).unwrap_or(u16::MAX),
                    args,
                    result,
                    returns,
                }
            })
            .collect()
    }

    /// The arguments a shell pulls a view with: `ViewArgs_<View>`, a field
    /// per parameter in their order; none for a view without parameters.
    fn view_args(&mut self, view: &ViewRoot) {
        if view.params.is_empty() {
            return;
        }
        let at = format!("the view `{}`", view.name);
        let fields = self.params(&view.params, &at);
        self.define(CrossingType {
            name: crate::view_args_table(&view.name),
            origin: Origin::ViewArgs {
                view: view.name.unraw(),
            },
            shape: Shape::Table(fields),
        });
    }

    /// A view's root table: its return type's table, or a wrapper
    /// `View_<View> { value }` around any other type. None for a view whose
    /// return is not reached (the reader's roots).
    fn view(&mut self, view: &ViewRoot) -> Option<crate::ViewTable> {
        let at = format!("the view `{}`", view.name);
        let returns = view.returns.as_ref()?;
        let mapped = self.map(returns, &at)?;
        let table = match mapped.flat() {
            Some(FlatType::Table(table)) if !mapped.is_optional() => table,
            Some(_) => {
                let name = format!("View_{}", pascal(&view.name.to_string()));
                self.helper(&name, vec![("value", mapped.clone())]);
                name
            }
            None => {
                self.problems.push(format!(
                    "{at} returns `{}`, a type without values",
                    type_text(returns)
                ));
                return None;
            }
        };
        Some(crate::ViewTable {
            view: view.name.clone(),
            table,
            mapped,
        })
    }

    /// The commands' (or the queries') tables: `<Model>Command_<Variant>` of
    /// the parameters, the union `<Model>Command` of them, the union
    /// `Event` of a table `Event_<Model>` per model, the root table
    /// `EventMessage` – what a shell emits is an event, which names one
    /// model's command. (The queries: `Query`, `Query_<Model>`,
    /// `QueryMessage`.) The root table is `EventMessage`, not `Event`: the
    /// union takes that name, and one namespace of a schema holds a name
    /// once.
    fn calls(&mut self, models: &[ModelRoots], kind: CallKind) {
        let (word, message_word, field, message_field, message) = match kind {
            CallKind::Command => ("Command", "Event", "command", "event", EVENT_MESSAGE),
            CallKind::Query => ("Query", "Query", "query", "query", QUERY_MESSAGE),
        };
        let mut model_members = Vec::new();
        for model in models {
            let calls = match kind {
                CallKind::Command => &model.commands,
                CallKind::Query => &model.queries,
            };
            if calls.is_empty() {
                continue;
            }
            let union = format!("{}{word}", model.model);
            let members = calls
                .iter()
                .filter_map(|call| {
                    let variant = self.call_variant(model, call, kind)?;
                    let table = format!("{union}_{variant}");
                    self.call_table(&table, model, call, kind);
                    Some(UnionMember { variant, table })
                })
                .collect();
            self.union(&union, Origin::Helper, members);
            let wrapper = format!("{message_word}_{}", model.model);
            let union_field = new_field(
                field,
                None,
                Mapped::Union {
                    ident: syn::Ident::new(&union, model.model.span()),
                },
                0,
            );
            self.define(CrossingType {
                name: wrapper.clone(),
                origin: Origin::Helper,
                shape: Shape::Table(vec![union_field]),
            });
            model_members.push(UnionMember {
                variant: model.model.clone(),
                table: wrapper,
            });
        }
        if model_members.is_empty() {
            return;
        }
        self.union(message_word, Origin::Helper, model_members);
        let root = new_field(
            message_field,
            None,
            Mapped::Union {
                ident: syn::Ident::new(message_word, proc_macro2::Span::call_site()),
            },
            0,
        );
        self.define(CrossingType {
            name: message.to_string(),
            origin: Origin::Helper,
            shape: Shape::Table(vec![root]),
        });
    }

    /// The variant naming a call in its model's union: the function's name
    /// in Pascal case (`r#move` is `Move`); refused where that is no
    /// identifier.
    fn call_variant(
        &mut self,
        model: &ModelRoots,
        call: &CallRoot,
        kind: CallKind,
    ) -> Option<syn::Ident> {
        let name = pascal(&call.name.to_string());
        match syn::parse::Parser::parse_str(syn::Ident::parse_any, &name) {
            Ok(variant) => Some(variant),
            Err(_) => {
                let (model, function) = (model.model.unraw(), call.name.unraw());
                let subject = Subject::call(&model, &function, kind);
                self.refused.extend(Language::EVERY.map(|language| {
                    Refusal::new(
                        subject.clone(),
                        Against::Unspellable,
                        language,
                        format!("its name in Pascal case, `{name}`, is no identifier"),
                    )
                }));
                None
            }
        }
    }

    /// A call's table, a field per parameter in their order.
    fn call_table(&mut self, table: &str, model: &ModelRoots, call: &CallRoot, kind: CallKind) {
        let at = format!("`{}::{}`", model.model, call.name);
        let fields = self.params(&call.params, &at);
        self.define(CrossingType {
            name: table.to_string(),
            origin: Origin::Call {
                model: model.model.clone(),
                function: call.name.unraw(),
                kind,
            },
            shape: Shape::Table(fields),
        });
    }

    /// The fields of a call's or a view's parameters, in their order; a
    /// parameter of a type without values is left out.
    fn params(&mut self, params: &[(syn::Ident, Type)], at: &str) -> Vec<Field> {
        let mut fields = Vec::new();
        let mut slot = 0;
        for (name, tipe) in params {
            let at = format!("{at}'s parameter `{name}`");
            let Some(mapped) = self.map(tipe, &at) else {
                continue;
            };
            if mapped.flat().is_none() {
                continue;
            }
            let field = new_field(&unraw(name), None, mapped, slot);
            slot += slots(&field.flat);
            fields.push(field);
        }
        fields
    }

    /// A query's result: `<Model>QueryOutcome_<Variant> { value }`.
    fn query_results(&mut self, models: &[ModelRoots]) {
        for model in models {
            for query in &model.queries {
                let Some(returns) = &query.returns else {
                    continue;
                };
                let at = format!("the result of `{}::{}`", model.model, query.name);
                let Some(mapped) = self.map(returns, &at) else {
                    continue;
                };
                let name = format!(
                    "{}QueryOutcome_{}",
                    model.model,
                    pascal(&query.name.to_string())
                );
                let fields = match mapped.flat() {
                    Some(_) => vec![new_field("value", None, mapped, 0)],
                    None => Vec::new(),
                };
                self.define(CrossingType {
                    name,
                    origin: Origin::QueryResult {
                        model: model.model.clone(),
                        function: query.name.unraw(),
                    },
                    shape: Shape::Table(fields),
                });
            }
        }
    }

    /// A root table holding one value: `OpenMessage { open: <the app's
    /// type> }`.
    fn message(&mut self, name: &str, field: &str, tipe: &Type) {
        let at = format!("the {field} message");
        let Some(mapped) = self.map(tipe, &at) else {
            return;
        };
        let fields = match mapped.flat() {
            Some(_) => vec![new_field(field, None, mapped, 0)],
            None => Vec::new(),
        };
        self.define(CrossingType {
            name: name.to_string(),
            origin: Origin::Helper,
            shape: Shape::Table(fields),
        });
    }

    /// The root table of the open's answer: `OpenAnswer { constants:
    /// <the app's type>, outcome: OpenOutcome }` – no `constants` where the
    /// app marks no `#[amboss::shell_start]`.
    fn answer(&mut self, answer: &AnswerRoot) {
        let mut fields = Vec::new();
        if let Some(constants) = &answer.constants
            && let Some(mapped) =
                self.map(constants, "the app's constants (`#[amboss::shell_start]`)")
            && mapped.flat().is_some()
        {
            fields.push(("constants".to_string(), mapped));
        }
        if let Some(outcome) = self.map(&syn::parse_quote!(OpenOutcome), "the open's answer") {
            fields.push(("outcome".to_string(), outcome));
        }
        self.helper_named(OPEN_ANSWER, fields);
    }

    /// The root table of an error: `ErrorMessage { error: ProcessingError,
    /// message: string }` – the error, and its display text.
    fn error_message(&mut self, tipe: &Type) {
        let at = "the error message".to_string();
        let Some(mapped) = self.map(tipe, &at) else {
            return;
        };
        let mut fields = match mapped.flat() {
            Some(_) => vec![("error".to_string(), mapped)],
            None => Vec::new(),
        };
        fields.push(("message".to_string(), Mapped::Text(Text::String)));
        self.helper_named(ERROR_MESSAGE, fields);
    }

    /// A worded value (`#[amboss::worded]`) where no view holds it: every
    /// table reached from a root that is not a view's return – a command's,
    /// a query's or a view's parameters, a query's result, a shell
    /// function's, the error, what a shell opens with and is answered –,
    /// each a problem naming where. Only a pulled view is written with the
    /// app's phrasing, and no shell sends a worded value.
    fn check_worded(&mut self, roots: &Roots) {
        let mut starts: Vec<(String, String, &str)> = Vec::new();
        for crossing in self.types.values() {
            let (at, why) = match &crossing.origin {
                Origin::Call { .. } | Origin::ViewArgs { .. } | Origin::ShellFnArgs { .. } => {
                    (describe(&crossing.origin), SENT)
                }
                Origin::QueryResult { .. } | Origin::ShellFnResult { .. } => {
                    (describe(&crossing.origin), NOT_A_VIEW)
                }
                Origin::Helper => match crossing.name.as_str() {
                    OPEN_MESSAGE => ("the open message".to_string(), SENT),
                    OPEN_VIEWS => ("the views named at the open".to_string(), SENT),
                    ERROR_MESSAGE => ("the error message".to_string(), NOT_A_VIEW),
                    OPEN_ANSWER => ("the open's answer".to_string(), NOT_A_VIEW),
                    _ => continue,
                },
                _ => continue,
            };
            starts.push((crossing.name.clone(), at, why));
        }
        for tipe in &roots.types {
            if let Type::Path(path) = tipe
                && let Some(segment) = path.path.segments.last()
                && self.types.contains_key(&segment.ident.to_string())
            {
                let at = format!("the root `{}`", type_text(tipe));
                starts.push((segment.ident.to_string(), at, NOT_A_VIEW));
            }
        }
        let mut problems = Vec::new();
        for (start, at, why) in starts {
            let mut seen = BTreeSet::new();
            let mut next = vec![start.clone()];
            while let Some(name) = next.pop() {
                if !seen.insert(name.clone()) {
                    continue;
                }
                match self.types.get(&name).map(|crossing| &crossing.shape) {
                    Some(Shape::Table(fields)) => {
                        for field in fields {
                            if let Some(worded) = field.mapped.worded() {
                                let place = if name == start {
                                    format!("`{}`", field.name)
                                } else {
                                    format!("`{name}.{}`", field.name)
                                };
                                problems.push(format!(
                                    "{at}: {place} holds `{worded}`, marked \
                                     `#[amboss::worded]` – a worded type crosses in a view \
                                     only, as its phrase; {why}"
                                ));
                                // Named once: not again at its entry or wrapper.
                                continue;
                            }
                            next.extend(field.flat.names());
                        }
                    }
                    Some(Shape::Union(members)) => {
                        next.extend(members.iter().map(|member| member.table.clone()));
                    }
                    Some(Shape::Struct(_) | Shape::Enum { .. }) | None => {}
                }
            }
        }
        self.problems.extend(problems);
    }

    /// Maps the named types reached until none is left.
    fn drain(&mut self) {
        while let Some(name) = self.queue.pop_front() {
            match self.find(&name) {
                Some(Found::Struct(item, origin)) => self.struct_table(&name, item, origin),
                Some(Found::Enum(item, origin)) => self.enum_type(&name, item, origin),
                None => {}
            }
        }
    }

    fn find(&self, name: &str) -> Option<Found<'a>> {
        if let Some(item) = self.generated.get(name) {
            let origin = |ident: &syn::Ident| Origin::Generated {
                ident: ident.clone(),
            };
            return match item {
                Item::Struct(item) => Some(Found::Struct(item, origin(&item.ident))),
                Item::Enum(item) => Some(Found::Enum(item, origin(&item.ident))),
                _ => None,
            };
        }
        let origin = |ident: &syn::Ident| {
            self.registry.module_of(name).map(|module| Origin::Scanned {
                ident: ident.clone(),
                module: module.clone(),
            })
        };
        if let Some(item) = self.registry.get_struct(name) {
            return origin(&item.ident).map(|origin| Found::Struct(item, origin));
        }
        if let Some(item) = self.registry.get_enum(name) {
            return origin(&item.ident).map(|origin| Found::Enum(item, origin));
        }
        None
    }

    /// A struct's table: its fields in declaration order (`field0`, … for
    /// a tuple struct's; none for a unit struct) – or, all of them
    /// fixed-size, its `struct`.
    fn struct_table(&mut self, name: &str, item: &ItemStruct, origin: Origin) {
        if self.fixed_struct(item, &mut Vec::new()).is_some() {
            if let Some(layout) = self.struct_layout(name, item) {
                self.define(CrossingType {
                    name: name.to_string(),
                    origin,
                    shape: Shape::Struct(layout),
                });
            }
            return;
        }
        let fields = self.fields(&item.fields, name);
        self.define(CrossingType {
            name: name.to_string(),
            origin,
            shape: Shape::Table(fields),
        });
    }

    /// A struct of fixed-size fields laid out as flatc lays it out: each
    /// field at the next offset of its alignment, the size padded to the
    /// largest alignment.
    fn struct_layout(&mut self, name: &str, item: &ItemStruct) -> Option<StructLayout> {
        let mut fields = Vec::new();
        let mut offset = 0;
        let mut align = 1;
        for (index, field) in item.fields.iter().enumerate() {
            let (field_name, member) = match &field.ident {
                Some(ident) => (unraw(ident), syn::Member::Named(ident.clone())),
                None => (format!("field{index}"), syn::Member::Unnamed(index.into())),
            };
            let at = format!("`{name}.{field_name}`");
            let mapped = self.map(&field.ty, &at)?;
            let fixed = self.fixed(&field.ty, &mut vec![name.to_string()]);
            let (Some(fixed), Some((element, array))) = (fixed, inline_part(&mapped)) else {
                self.problems.push(format!(
                    "{at}: the struct's field is no fixed-size value the schema lays out"
                ));
                return None;
            };
            let start = align_up(offset, fixed.align);
            fields.push(StructField {
                name: field_name,
                member,
                mapped,
                element,
                array,
                element_size: fixed.size / array.unwrap_or(1).max(1),
                offset: start,
            });
            offset = start + fixed.size;
            align = align.max(fixed.align);
        }
        Some(StructLayout {
            fields,
            size: align_up(offset, align),
            align,
        })
    }

    /// The bytes and the alignment of a struct all of whose fields are
    /// fixed-size, as flatc lays it out – `None` for any other: a field of
    /// another kind, a unit struct, a generic one, one larger than
    /// [`MOST_STRUCT_BYTES`], one holding itself (`visiting`: the structs
    /// being laid out).
    fn fixed_struct(&self, item: &ItemStruct, visiting: &mut Vec<String>) -> Option<Fixed> {
        let name = item.ident.to_string();
        let generic = item.generics.type_params().next().is_some()
            || item.generics.const_params().next().is_some();
        if generic || visiting.contains(&name) || item.fields.is_empty() {
            return None;
        }
        if let Fields::Unnamed(unnamed) = &item.fields
            && unnamed.unnamed.len() == 1
        {
            // A newtype is its inner type's value.
            visiting.push(name);
            let inner = self.fixed(&unnamed.unnamed[0].ty, visiting);
            visiting.pop();
            return inner;
        }
        visiting.push(name);
        let laid_out = self.fixed_fields(&item.fields, visiting);
        visiting.pop();
        laid_out.filter(|fixed| fixed.size <= MOST_STRUCT_BYTES)
    }

    fn fixed_fields(&self, fields: &Fields, visiting: &mut Vec<String>) -> Option<Fixed> {
        let mut offset = 0;
        let mut align = 1;
        for field in fields {
            let fixed = self.fixed(&field.ty, visiting)?;
            offset = align_up(offset, fixed.align) + fixed.size;
            align = align.max(fixed.align);
        }
        Some(Fixed {
            size: align_up(offset, align),
            align,
        })
    }

    /// The bytes and the alignment of a value of the type where it is
    /// fixed-size: a scalar, a fieldless enum (its repr), a struct of such
    /// fields or a newtype over one, an array `[T; n]` of a number of
    /// them – not of arrays, which FlatBuffers does not nest.
    fn fixed(&self, tipe: &Type, visiting: &mut Vec<String>) -> Option<Fixed> {
        match tipe {
            Type::Paren(paren) => self.fixed(&paren.elem, visiting),
            Type::Group(group) => self.fixed(&group.elem, visiting),
            Type::Array(array) => {
                let len = array_len(&array.len).filter(|len| *len > 0)?;
                if matches!(&*array.elem, Type::Array(_)) {
                    return None;
                }
                let element = self.fixed(&array.elem, visiting)?;
                Some(Fixed {
                    size: element.size.checked_mul(len)?,
                    align: element.align,
                })
            }
            Type::Path(path) if path.qself.is_none() => {
                let segment = path.path.segments.last()?;
                if !segment.arguments.is_empty() {
                    return None;
                }
                let name = segment.ident.to_string();
                if let Some((scalar, _)) = scalar_of(&name) {
                    return Some(Fixed::of(scalar));
                }
                // A `String` is text, as `map` maps it, whatever the scan holds.
                if name == "String" {
                    return None;
                }
                let found = self.find(&name)?;
                if worded(&found).is_some() {
                    return None;
                }
                match found {
                    Found::Struct(item, _) => self.fixed_struct(item, visiting),
                    Found::Enum(item, _) => {
                        let fieldless = !item.variants.is_empty()
                            && item
                                .variants
                                .iter()
                                .all(|variant| variant.fields.is_empty())
                            && item.generics.params.is_empty();
                        fieldless.then(|| Fixed::of(enum_repr(item)))
                    }
                }
            }
            _ => None,
        }
    }

    /// A fieldless enum's `enum`, or a data enum's `union` and its
    /// variants' tables `<Enum>_<Variant>`; a variant holding a type
    /// without values is left out.
    fn enum_type(&mut self, name: &str, item: &ItemEnum, origin: Origin) {
        if item
            .variants
            .iter()
            .all(|variant| variant.fields.is_empty())
        {
            let variants: Vec<String> = item
                .variants
                .iter()
                .map(|variant| unraw(&variant.ident))
                .collect();
            self.define(CrossingType {
                name: name.to_string(),
                origin,
                shape: Shape::Enum {
                    repr: enum_repr(item),
                    variants,
                },
            });
            return;
        }
        let inhabited: Vec<&syn::Variant> = item
            .variants
            .iter()
            .filter(|variant| !self.holds_absent(&variant.fields))
            .collect();
        let members: Vec<UnionMember> = inhabited
            .into_iter()
            .map(|variant| {
                let ident = variant.ident.unraw();
                let table = format!("{name}_{ident}");
                let fields = self.fields(&variant.fields, &format!("{name}::{ident}"));
                self.define(CrossingType {
                    name: table.clone(),
                    origin: Origin::Variant {
                        owner: item.ident.clone(),
                        variant: ident.clone(),
                    },
                    shape: Shape::Table(fields),
                });
                UnionMember {
                    variant: ident,
                    table,
                }
            })
            .collect();
        if members.len() > MOST_UNION_MEMBERS {
            self.problems.push(format!(
                "`{name}` has {} variants with data; a union holds at most {MOST_UNION_MEMBERS}",
                members.len()
            ));
        }
        self.union(name, origin, members);
    }

    /// Whether a variant's fields hold a type without values.
    fn holds_absent(&self, fields: &Fields) -> bool {
        fields.iter().any(|field| self.is_empty_enum(&field.ty))
    }

    /// Whether the type is an empty enum (behind a pointer too).
    fn is_empty_enum(&self, tipe: &Type) -> bool {
        match tipe {
            Type::Reference(reference) => self.is_empty_enum(&reference.elem),
            Type::Paren(paren) => self.is_empty_enum(&paren.elem),
            Type::Path(path) => path.path.segments.last().is_some_and(|segment| {
                let name = segment.ident.to_string();
                match name.as_str() {
                    "Box" | "Arc" | "Rc" => type_arguments(segment)
                        .first()
                        .is_some_and(|inner| self.is_empty_enum(inner)),
                    _ => matches!(self.find(&name), Some(Found::Enum(item, _)) if item.variants.is_empty()),
                }
            }),
            _ => false,
        }
    }

    /// A struct's or a variant's fields, mapped, with their slots; a field
    /// holding a type without values is left out.
    fn fields(&mut self, fields: &Fields, owner: &str) -> Vec<Field> {
        let mut mapped_fields = Vec::new();
        let mut slot = 0;
        for (index, field) in fields.iter().enumerate() {
            let (name, member) = match &field.ident {
                Some(ident) => (unraw(ident), syn::Member::Named(ident.clone())),
                None => (format!("field{index}"), syn::Member::Unnamed(index.into())),
            };
            let at = format!("`{owner}.{name}`");
            let Some(mapped) = self.map(&field.ty, &at) else {
                continue;
            };
            if mapped.flat().is_none() {
                continue;
            }
            let field = new_field(&name, Some(member), mapped, slot);
            slot += slots(&field.flat);
            mapped_fields.push(field);
        }
        mapped_fields
    }

    /// Maps a type expression; a type that crosses no shell is noted as a
    /// problem at `at`.
    pub(crate) fn map(&mut self, tipe: &Type, at: &str) -> Option<Mapped> {
        match tipe {
            Type::Paren(paren) => self.map(&paren.elem, at),
            Type::Group(group) => self.map(&group.elem, at),
            Type::Reference(reference) => match &*reference.elem {
                Type::Slice(slice) => self.seq(Seq::Slice, &slice.elem, at),
                Type::Path(path) if path.path.is_ident("str") => Some(Mapped::Text(Text::Str)),
                inner => self.indirect(Indirection::Ref, inner, at),
            },
            Type::Array(array) => self.seq(
                Seq::Array {
                    len: array_len(&array.len),
                },
                &array.elem,
                at,
            ),
            Type::Tuple(tuple) if tuple.elems.is_empty() => {
                self.unit();
                Some(Mapped::Unit)
            }
            Type::Tuple(tuple) => self.tuple(tuple, at),
            Type::Path(path) if path.qself.is_none() => self.path(&path.path, tipe, at),
            _ => self.refuse(tipe, at, "a type of this kind crosses no shell"),
        }
    }

    fn path(&mut self, path: &syn::Path, tipe: &Type, at: &str) -> Option<Mapped> {
        let segment = path.segments.last()?;
        let name = segment.ident.to_string();
        let arguments = type_arguments(segment);
        let first = arguments.first().copied();
        if let Some((scalar, width)) = scalar_of(&name) {
            return Some(Mapped::Scalar { scalar, width });
        }
        match (name.as_str(), first) {
            ("String", _) => return Some(Mapped::Text(Text::String)),
            ("Option", Some(inner)) => return self.option(inner, at),
            ("Vec", Some(inner)) => return self.seq(Seq::Vec, inner, at),
            ("VecDeque", Some(inner)) => return self.seq(Seq::VecDeque, inner, at),
            ("HashSet", Some(inner)) => return self.seq(Seq::HashSet, inner, at),
            ("BTreeSet", Some(inner)) => return self.seq(Seq::BTreeSet, inner, at),
            ("HashMap", Some(_)) => return self.map_of(MapKind::HashMap, &arguments, at),
            ("BTreeMap", Some(_)) => return self.map_of(MapKind::BTreeMap, &arguments, at),
            ("Box", Some(inner)) => {
                return match inner {
                    Type::Path(inner_path) if inner_path.path.is_ident("str") => {
                        Some(Mapped::Text(Text::BoxStr))
                    }
                    Type::Slice(slice) => self.seq(Seq::BoxSlice, &slice.elem, at),
                    _ => self.indirect(Indirection::Box, inner, at),
                };
            }
            ("Arc", Some(inner)) => return self.indirect(Indirection::Arc, inner, at),
            ("Rc", Some(inner)) => return self.indirect(Indirection::Rc, inner, at),
            ("Cow", Some(inner)) => {
                return match inner {
                    Type::Path(inner_path) if inner_path.path.is_ident("str") => {
                        Some(Mapped::Text(Text::Cow))
                    }
                    _ => self.indirect(Indirection::Cow, inner, at),
                };
            }
            _ => {}
        }
        let found = self.find(&name);
        if found.is_none() && name == "Uuid" {
            return Some(Mapped::Uuid);
        }
        let Some(found) = found else {
            return self.refuse(
                tipe,
                at,
                "is neither a struct nor an enum of the crate's scan or of a contract it names",
            );
        };
        let generics = match &found {
            Found::Struct(item, _) => &item.generics,
            Found::Enum(item, _) => &item.generics,
        };
        if generics.type_params().next().is_some() || generics.const_params().next().is_some() {
            return self.refuse(tipe, at, "is generic; a crossing type is plain data");
        }
        self.note_withheld(&name, &found);
        if let Some(ident) = worded(&found) {
            return Some(Mapped::Worded {
                ident,
                phrase: syn::Ident::new(PHRASE_UNION, proc_macro2::Span::call_site()),
            });
        }
        match found {
            Found::Struct(item, _) => match &item.fields {
                Fields::Unnamed(unnamed) if unnamed.unnamed.len() == 1 => {
                    self.newtype(&item.ident, &unnamed.unnamed[0].ty, at)
                }
                _ => {
                    self.reached(&name);
                    let ident = item.ident.clone();
                    if self.fixed_struct(item, &mut Vec::new()).is_some() {
                        Some(Mapped::Struct { ident })
                    } else {
                        Some(Mapped::Table { ident })
                    }
                }
            },
            Found::Enum(item, _) if item.variants.is_empty() => Some(Mapped::Absent),
            Found::Enum(item, _) if item.variants.iter().all(|v| v.fields.is_empty()) => {
                self.reached(&name);
                Some(Mapped::Enum {
                    ident: item.ident.clone(),
                    repr: enum_repr(item),
                })
            }
            Found::Enum(item, _)
                if item
                    .variants
                    .iter()
                    .all(|variant| self.holds_absent(&variant.fields)) =>
            {
                Some(Mapped::Absent)
            }
            Found::Enum(item, _) => {
                self.reached(&name);
                Some(Mapped::Union {
                    ident: item.ident.clone(),
                })
            }
        }
    }

    /// Takes the type's name among the withheld ones where it is marked so:
    /// the typed layers print no value of it. A mark under `cfg_attr` is a
    /// problem – the layers know none of the core's cfgs.
    fn note_withheld(&mut self, name: &str, found: &Found<'_>) {
        let attrs = match found {
            Found::Struct(item, _) => &item.attrs,
            Found::Enum(item, _) => &item.attrs,
        };
        if is_marked(attrs, WITHHELD) {
            self.withheld.insert(name.to_string());
        }
        if is_marked_under_cfg(attrs, WITHHELD) {
            self.problems.push(format!(
                "`{name}` is marked `#[amboss::withheld]` under `cfg_attr`: the typed layers are \
                 written whatever the core's cfgs are – mark it always"
            ));
        }
    }

    /// A struct of one unnamed field: transparent.
    fn newtype(&mut self, ident: &syn::Ident, inner: &Type, at: &str) -> Option<Mapped> {
        let name = ident.to_string();
        if self.newtypes.contains(&name) {
            self.problems
                .push(format!("{at}: the newtype `{name}` holds itself"));
            return None;
        }
        self.newtypes.push(name);
        let inner = self.map(inner, &format!("{at} (in `{ident}`)"));
        self.newtypes.pop();
        Some(Mapped::Newtype {
            ident: ident.clone(),
            inner: Box::new(inner?),
        })
    }

    fn option(&mut self, inner: &Type, at: &str) -> Option<Mapped> {
        let inner = self.map(inner, at)?;
        if inner.is_optional() {
            return self.refuse_text(at, "an `Option` of an `Option` has two `None`s");
        }
        let flat = inner.flat()?;
        let wrapper = flat.is_inline().then(|| {
            let name = format!("Opt{}", inner.fragment());
            self.helper(&name, vec![("value", inner.clone())]);
            name
        });
        Some(Mapped::Option {
            inner: Box::new(inner),
            wrapper,
        })
    }

    fn seq(&mut self, seq: Seq, element: &Type, at: &str) -> Option<Mapped> {
        let inner = self.map(element, at)?;
        let is_byte = matches!(
            inner,
            Mapped::Scalar {
                scalar: Scalar::U8,
                width: crate::mapping::Width::Exact
            }
        );
        if is_byte
            && matches!(
                seq,
                Seq::Vec | Seq::Slice | Seq::Array { .. } | Seq::BoxSlice
            )
        {
            return Some(Mapped::Bytes(seq));
        }
        let flat = inner.flat()?;
        let entry = (!flat.is_vector_element() || inner.is_optional()).then(|| {
            let name = format!("{}Entry", inner.fragment());
            self.helper(&name, vec![("value", inner.clone())]);
            name
        });
        Some(Mapped::Seq {
            seq,
            inner: Box::new(inner),
            entry,
        })
    }

    fn map_of(&mut self, map: MapKind, arguments: &[&Type], at: &str) -> Option<Mapped> {
        let [key, value, ..] = arguments else {
            return self.refuse_text(at, "a map names its key and its value");
        };
        let key = self.map(key, at)?;
        let value = self.map(value, at)?;
        if key.flat().is_none() || value.flat().is_none() {
            return Some(Mapped::Absent);
        }
        let entry = format!("{}{}Entry", key.fragment(), value.fragment());
        self.helper(&entry, vec![("key", key.clone()), ("value", value.clone())]);
        Some(Mapped::Map {
            map,
            key: Box::new(key),
            value: Box::new(value),
            entry,
        })
    }

    fn tuple(&mut self, tuple: &syn::TypeTuple, at: &str) -> Option<Mapped> {
        let items = tuple
            .elems
            .iter()
            .map(|element| self.map(element, at))
            .collect::<Option<Vec<_>>>()?;
        if items.iter().any(|item| item.flat().is_none()) {
            return Some(Mapped::Absent);
        }
        let name = format!(
            "{}Tuple",
            items.iter().map(Mapped::fragment).collect::<String>()
        );
        let named: Vec<(String, Mapped)> = items
            .iter()
            .enumerate()
            .map(|(index, item)| (format!("field{index}"), item.clone()))
            .collect();
        self.helper_named(&name, named);
        Some(Mapped::Tuple { name, items })
    }

    fn indirect(&mut self, via: Indirection, inner: &Type, at: &str) -> Option<Mapped> {
        let inner = self.map(inner, at)?;
        Some(Mapped::Indirect {
            via,
            inner: Box::new(inner),
        })
    }

    fn unit(&mut self) {
        self.define(CrossingType {
            name: UNIT.to_string(),
            origin: Origin::Helper,
            shape: Shape::Table(Vec::new()),
        });
    }

    fn helper(&mut self, name: &str, fields: Vec<(&str, Mapped)>) {
        let named = fields
            .into_iter()
            .map(|(field, mapped)| (field.to_string(), mapped))
            .collect();
        self.helper_named(name, named);
    }

    /// A table of the schema's own, its fields in the order given.
    fn helper_named(&mut self, name: &str, fields: Vec<(String, Mapped)>) {
        let mut slot = 0;
        let fields = fields
            .into_iter()
            .map(|(field, mapped)| {
                let field = new_field(&field, None, mapped, slot);
                slot += slots(&field.flat);
                field
            })
            .collect();
        self.define(CrossingType {
            name: name.to_string(),
            origin: Origin::Helper,
            shape: Shape::Table(fields),
        });
    }

    fn union(&mut self, name: &str, origin: Origin, members: Vec<UnionMember>) {
        self.define(CrossingType {
            name: name.to_string(),
            origin,
            shape: Shape::Union(members),
        });
    }

    /// Takes a schema type; a second, different one of the same name is
    /// refused, and so is a field `x_type` beside a union `x` – the name of
    /// the union's type tag in the `.fbs` –, one named as an element of an
    /// array beside it, and one that takes the name the `.fbs` renames a
    /// field beside it to ([`renamed_clashes`]).
    fn define(&mut self, crossing: CrossingType) {
        let subject = Subject::of(&crossing);
        let named: Vec<(String, String)> = match &crossing.shape {
            Shape::Table(fields) => fields
                .iter()
                .map(|field| (field.name.clone(), field.fbs_name()))
                .collect(),
            Shape::Struct(layout) => layout
                .fields
                .iter()
                .map(|field| (field.name.clone(), field.fbs_name()))
                .collect(),
            Shape::Enum { .. } | Shape::Union(_) => Vec::new(),
        };
        if let Shape::Table(fields) = &crossing.shape {
            for (field, (name, fbs)) in fields.iter().zip(&named) {
                if !matches!(field.flat, FlatType::Union(_)) {
                    continue;
                }
                let tag = format!("{fbs}_type");
                if let Some((other, _)) = named.iter().find(|(_, other)| *other == tag) {
                    self.refused.extend(clash(
                        &Subject::field(&crossing, name),
                        &Subject::field(&crossing, other),
                        &FLATCS,
                        "the `.fbs` names the type of the union so",
                    ));
                }
            }
        }
        if let Shape::Struct(layout) = &crossing.shape {
            let parts = layout.fields.iter().flat_map(|field| {
                let subject = Subject::field(&crossing, &field.name);
                let parts = field.parts().into_iter();
                parts.map(move |(part, _)| (part, subject.clone()))
            });
            let mut owners: BTreeMap<String, Subject> = BTreeMap::new();
            for (part, owner) in parts {
                let why = format!("the `.fbs` names an element of the array `{part}`");
                match owners.get(&part) {
                    Some(first) => self.refused.extend(clash(first, &owner, &FLATCS, &why)),
                    None => {
                        owners.insert(part, owner);
                    }
                }
            }
        }
        self.refused.extend(renamed_clashes(&crossing, &named));
        match self.types.get(&crossing.name) {
            Some(known) if *known == crossing => {}
            Some(known) if Subject::of(known) == subject => self.problems.push(format!(
                "two types of the schema are named `{}`: {} and {}",
                crossing.name,
                describe(&known.origin),
                describe(&crossing.origin)
            )),
            Some(known) => self.refused.extend(clash(
                &Subject::of(known),
                &subject,
                &Language::EVERY,
                &format!("both are the schema's type `{}`", crossing.name),
            )),
            None => {
                self.types.insert(crossing.name.clone(), crossing);
            }
        }
    }

    fn reached(&mut self, name: &str) {
        if self.queued.insert(name.to_string()) {
            self.queue.push_back(name.to_string());
        }
    }

    fn refuse(&mut self, tipe: &Type, at: &str, why: &str) -> Option<Mapped> {
        self.problems
            .push(format!("{at}: `{}` {why}", type_text(tipe)));
        None
    }

    fn refuse_text(&mut self, at: &str, why: &str) -> Option<Mapped> {
        self.problems.push(format!("{at}: {why}"));
        None
    }
}

/// The languages flatc writes code in.
const FLATCS: [Language; 2] = [Language::Dart, Language::Swift];

/// The names the readers `flatc` writes derive from the schema's names –
/// a table's builder, a union's type id, the class flatc's Dart reader
/// names it ([`dart_type`]), its Swift struct ([`flatc_swift_type`]) – and
/// the class the Kotlin typed layer names it ([`kotlin_type`]), that two
/// types would share: each is one type's only.
pub(crate) fn name_clashes(types: &[CrossingType]) -> Vec<Refusal> {
    // A name's types, each with the languages whose code names it so.
    let mut derived: BTreeMap<String, Vec<(&CrossingType, BTreeSet<Language>)>> = BTreeMap::new();
    let mut derive = |name: String, crossing, languages: &[Language]| {
        let owners = derived.entry(name).or_default();
        match owners.iter_mut().find(|(owner, _)| *owner == crossing) {
            Some((_, known)) => known.extend(languages),
            None => owners.push((crossing, languages.iter().copied().collect())),
        }
    };
    for crossing in types {
        let suffixes: &[&str] = match crossing.shape {
            Shape::Table(_) => &["", "Builder", "ObjectBuilder", "Args", "Offset", "T"],
            Shape::Struct(_) => &["", "Builder", "ObjectBuilder", "T"],
            Shape::Union(_) => &["", "TypeId", "UnionTableOffset", "T"],
            Shape::Enum { .. } => &[""],
        };
        for suffix in suffixes {
            derive(format!("{}{suffix}", crossing.name), crossing, &FLATCS);
            let dart = dart_type(&crossing.name);
            derive(format!("{dart}{suffix}"), crossing, &[Language::Dart]);
        }
        // The Kotlin typed layer names a type's class only, a keyword
        // escaped (`Any` and `Any_` are both `Any_`); flatc's Swift code
        // the struct of the namespaced name, a keyword escaped (`Type` and
        // `Type_` are both `amboss_Type_`).
        derive(kotlin_type(&crossing.name), crossing, &[Language::Kotlin]);
        let swift = flatc_swift_type(&crossing.name);
        derive(swift, crossing, &[Language::Swift]);
        // flatc's Swift code names a struct's mutable view `<name>_Mutable`.
        if matches!(crossing.shape, Shape::Struct(_)) {
            let mutable = flatc_swift_type(&format!("{}_Mutable", crossing.name));
            derive(mutable, crossing, &[Language::Swift]);
        }
    }
    // Two types that share names share the first of them, in what is told.
    let mut shared: BTreeMap<(&str, &str), (String, BTreeSet<Language>)> = BTreeMap::new();
    for (name, owners) in &derived {
        let Some(((first, named), others)) = owners.split_first() else {
            continue;
        };
        for (other, also_named) in others {
            let both: BTreeSet<Language> = named.intersection(also_named).copied().collect();
            let languages = if both.is_empty() {
                named.union(also_named).copied().collect()
            } else {
                both
            };
            shared
                .entry((&first.name, &other.name))
                .or_insert_with(|| (name.clone(), BTreeSet::new()))
                .1
                .extend(languages);
        }
    }
    let subject = |name: &str| {
        let crossing = types.iter().find(|crossing| crossing.name == name);
        crossing.map(Subject::of)
    };
    let mut refused = Vec::new();
    for ((first, other), (name, languages)) in shared {
        if let (Some(first), Some(other)) = (subject(first), subject(other)) {
            let languages: Vec<Language> = languages.into_iter().collect();
            let why = format!("the readers of both name a type `{name}`");
            refused.extend(clash(&first, &other, &languages, &why));
        }
    }
    refused
}

/// The fields – each its name and its name in the `.fbs` – that take the
/// name the `.fbs` renames one beside them to (`amboss_<name>`), as it is or
/// as flatc's code converts it (lowerCamel, snake case): two fields of one
/// name do not compile in flatc's code.
fn renamed_clashes(crossing: &CrossingType, named: &[(String, String)]) -> Vec<Refusal> {
    let spelled = |fbs: &str| {
        [
            fbs.to_string(),
            to_camel_case(&camel_to_snake(fbs), false),
            camel_to_snake(fbs),
        ]
    };
    let mut refused = Vec::new();
    for (index, (name, fbs)) in named.iter().enumerate() {
        if name == fbs {
            continue;
        }
        let renamed = spelled(fbs);
        let others = named
            .iter()
            .enumerate()
            .filter(|(other_index, _)| *other_index != index);
        for (_, (other, other_fbs)) in others {
            let taken = spelled(other_fbs);
            if let Some(shared) = renamed
                .iter()
                .zip(&taken)
                .find_map(|(one, two)| (one == two).then_some(one))
            {
                let why = format!(
                    "the `.fbs` renames `{name}` `{fbs}`, which flatc's code names `{shared}`, as \
                     it does `{other}`"
                );
                refused.extend(clash(
                    &Subject::field(crossing, name),
                    &Subject::field(crossing, other),
                    &FLATCS,
                    &why,
                ));
            }
        }
    }
    refused
}

/// The root tables of the messages: what a shell emits (an event), asks
/// (a query), is refused with (an error).
pub const EVENT_MESSAGE: &str = "EventMessage";
pub const QUERY_MESSAGE: &str = "QueryMessage";
pub const ERROR_MESSAGE: &str = "ErrorMessage";
/// What a shell opens the app with: `OpenMessage { open }`.
pub const OPEN_MESSAGE: &str = "OpenMessage";
/// The views a shell names at its open: `OpenViews { views }`.
pub const OPEN_VIEWS: &str = "OpenViews";
/// The open's answer: `OpenAnswer { constants, outcome }`.
pub const OPEN_ANSWER: &str = "OpenAnswer";

/// A table's field of the mapped type, at its slot; a field of a type
/// without values is never made (its caller leaves it out).
fn new_field(name: &str, member: Option<syn::Member>, mapped: Mapped, slot: u16) -> Field {
    let flat = mapped.flat().unwrap_or(FlatType::Table(UNIT.to_string()));
    Field {
        name: name.to_string(),
        member,
        mapped,
        flat,
        slot,
    }
}

/// An array's length where the type spells it as a number (`[u8; 32]`);
/// `None` for a constant's name (`[u8; SEED_BYTES]`).
fn array_len(len: &syn::Expr) -> Option<usize> {
    match len {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Int(int),
            ..
        }) => int.base10_parse().ok(),
        _ => None,
    }
}

/// What a struct's field holds: one scalar, enum or struct – or an
/// array's elements of one (`[T; n]`, `n` a number) – as its element and
/// the array's length; `None` for anything else.
fn inline_part(mapped: &Mapped) -> Option<(FlatType, Option<usize>)> {
    match mapped {
        Mapped::Scalar { scalar, .. } => Some((FlatType::Scalar(*scalar), None)),
        Mapped::Enum { ident, repr } => Some((FlatType::Enum(ident.to_string(), *repr), None)),
        Mapped::Struct { ident } => Some((FlatType::Struct(ident.to_string()), None)),
        Mapped::Newtype { inner, .. } => inline_part(inner),
        Mapped::Bytes(Seq::Array { len: Some(len) }) => {
            Some((FlatType::Scalar(Scalar::U8), Some(*len)))
        }
        Mapped::Seq {
            seq: Seq::Array { len: Some(len) },
            inner,
            entry: None,
        } => match inline_part(inner)? {
            (element, None) => Some((element, Some(*len))),
            (_, Some(_)) => None,
        },
        _ => None,
    }
}

/// The slots a field takes: two for a union (its type, its value).
fn slots(flat: &FlatType) -> u16 {
    match flat {
        FlatType::Union(_) => 2,
        _ => 1,
    }
}

/// A fieldless enum's scalar: `ubyte`, `ushort` over 256 variants.
/// A fieldless enum's scalar: the width its `#[repr(u8)]` or
/// `#[repr(u16)]` names (`ViewKind` crosses as `u16`), else `ubyte`, or
/// `ushort` over 256 variants.
fn enum_repr(item: &ItemEnum) -> Scalar {
    match declared_repr(item) {
        Some(scalar) => scalar,
        None if item.variants.len() > 256 => Scalar::U16,
        None => Scalar::U8,
    }
}

/// The `u8` or `u16` an enum's `#[repr(…)]` names; any other `repr` is
/// left to the count of its variants.
fn declared_repr(item: &ItemEnum) -> Option<Scalar> {
    item.attrs
        .iter()
        .filter(|attr| attr.path().is_ident("repr"))
        .find_map(|attr| {
            let mut declared = None;
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("u8") {
                    declared = Some(Scalar::U8);
                } else if meta.path.is_ident("u16") {
                    declared = Some(Scalar::U16);
                }
                Ok(())
            })
            .ok()?;
            declared
        })
}

/// `add_book` is `AddBook`, a raw identifier's without its `r#` (`r#move`
/// is `Move`).
pub(crate) fn pascal(snake: &str) -> String {
    snake
        .strip_prefix("r#")
        .unwrap_or(snake)
        .split('_')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect()
}

/// A field's name without its raw prefix (`r#type` is `type`).
fn unraw(ident: &syn::Ident) -> String {
    let name = ident.to_string();
    name.strip_prefix("r#").map(str::to_string).unwrap_or(name)
}

/// Why a worded value may not stand in what a shell sends.
const SENT: &str = "a shell never sends one";
/// Why a worded value may not stand in what is written without a view.
const NOT_A_VIEW: &str = "only a pulled view is written with the app's phrasing";

/// The type's name where it is marked `#[amboss::worded]`: it crosses as
/// its phrase. An empty enum is no value, worded or not.
fn worded(found: &Found<'_>) -> Option<syn::Ident> {
    let (ident, attrs) = match found {
        Found::Struct(item, _) => (&item.ident, &item.attrs),
        Found::Enum(item, _) if item.variants.is_empty() => return None,
        Found::Enum(item, _) => (&item.ident, &item.attrs),
    };
    is_marked(attrs, WORDED).then(|| ident.clone())
}

/// Whether a `cfg_attr` holds the mark.
fn is_marked_under_cfg(attrs: &[syn::Attribute], mark: &str) -> bool {
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("cfg_attr"))
        .filter_map(|attr| {
            attr.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            )
            .ok()
        })
        .any(|cfg_and_attrs| {
            cfg_and_attrs
                .iter()
                .skip(1)
                .any(|meta| meta.path().segments.last().is_some_and(|s| s.ident == mark))
        })
}

pub(crate) fn describe(origin: &Origin) -> String {
    match origin {
        Origin::Scanned { ident, module } => format!(
            "`{}::{ident}`",
            quote::ToTokens::to_token_stream(module)
                .to_string()
                .replace(' ', "")
        ),
        Origin::Generated { ident } => format!("the generated `{ident}`"),
        Origin::Variant { owner, variant } => format!("the variant `{owner}::{variant}`"),
        Origin::Call {
            model, function, ..
        } => format!("the parameters of `{model}::{function}`"),
        Origin::QueryResult { model, function } => {
            format!("the result of `{model}::{function}`")
        }
        Origin::ViewArgs { view } => format!("the parameters of the view `{view}`"),
        Origin::ShellFnArgs { function } => {
            format!("the parameters of the shell function `{function}`")
        }
        Origin::ShellFnResult { function } => {
            format!("the result of the shell function `{function}`")
        }
        Origin::Helper => "a table of the schema's own".to_string(),
    }
}
