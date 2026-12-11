//! What a shell sends, written by the Rust typed layer: its commands and
//! queries as the bytes of an `EventMessage` / `QueryMessage`, and the
//! arguments it pulls a view with as a `ViewArgs_<View>`, each from the
//! layer's values, through FlatBuffers' `FlatBufferBuilder`.
//!
//! | schema | Rust a shell sends |
//! |---|---|
//! | a model's commands (queries) | `pub mod <model>_event` (`<model>_queries`), a function per call returning the message's bytes, a parameter per the call's |
//! | a view's arguments | `pub mod view_args`, a function per view with parameters |
//! | the open message, the views named at the open | `pub mod shell_open`, a function `message` writing the `OpenMessage` and a function `views` writing the `OpenViews` |
//! | the shell functions | `pub mod shell_fns`: `ShellFns(call)`, a method per function – it writes the arguments, calls `call` with the function's kind and reads the result |
//! | table, union | the type the layer reads, a `write_flat` of its own where a message holds it |
//! | struct | the type the layer reads, a `write_flat` of its own returning its bytes (`InlineStruct`), pushed inline |
//! | enum, newtype, scalar, string, bytes, `Option`, list, set, map, tuple | as the layer reads them |
//!
//! A value is written at its field's voffset as the core's writer writes
//! it – a scalar where it is not its default, a reference always, an
//! `Option` absent for `None` –, so the core reads it as it reads its own
//! bytes. A set and a map are written in their order, so equal content
//! writes equal bytes; the core takes them in any order. What a table
//! refers to is written before the table.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use syn::ext::IdentExt as _;

use super::names::{rust_calls_module, rust_ident, unraw};
use super::{FLAT, Layer, is_positional, scalar_default};
use crate::crossing::{Field, FlatType, Shape};
use crate::mapping::{Indirection, Mapped, Seq, Width};
use crate::refusal::{Language, Refusal, Subject};
use crate::walk::{ModelCalls, Sent, fields_of, next_var, struct_layout};
use crate::{EVENT_MESSAGE, OPEN_MESSAGE, OPEN_VIEWS, QUERY_MESSAGE, Schema, ShellFnTables};

/// The module of the arguments a shell pulls the views with.
const VIEW_ARGS: &str = "view_args";

/// The module of what a shell opens the app with.
const SHELL_OPEN: &str = "shell_open";

/// The module of the shell functions.
const SHELL_FNS: &str = "shell_fns";

/// What the shell functions' module holds beside the functions: why a call
/// gave no value, and the functions' holder over the call.
const SHELL_FNS_HEAD: &str = r#"
    /// Why a shell function's call gave no value.
    #[derive(Debug, Clone, PartialEq)]
    pub enum CallError<E> {
        /// The call failed: what `call` answered – the core's refusal (an
        /// argument its type's validating function refused, the function's
        /// own error), or the transport's.
        Call(E),
        /// The result's bytes are not the function's result.
        Read(amboss_flat::FlatError),
    }

    /// The shell functions over `call`, which takes a function's kind and
    /// the bytes of its arguments and answers the bytes of its result: the
    /// core's `call_shell_fn` for a Rust shell, a transport's synchronous
    /// call elsewhere.
    #[derive(Debug, Clone, Copy)]
    pub struct ShellFns<C>(pub C);
"#;

/// The most parameters a function takes before clippy asks for fewer.
const MOST_PARAMETERS: usize = 7;

/// The helper writing a call's message.
const MESSAGE: &str = r#"
/// The bytes of an `EventMessage` (a `QueryMessage`) around the call's
/// table `call`: the model's table holding it as the member `call_tag` of
/// the model's union, the message holding that as the member `model_tag`.
fn message(
    mut builder: amboss_flat::flatbuffers::FlatBufferBuilder<'_>,
    call: amboss_flat::TableOffset,
    call_tag: u8,
    model_tag: u8,
) -> Vec<u8> {
    let start = builder.start_table();
    builder.push_slot::<u8>(4, call_tag, 0);
    builder.push_slot_always(6, call.as_union_value());
    let model = builder.end_table(start);
    let start = builder.start_table();
    builder.push_slot::<u8>(4, model_tag, 0);
    builder.push_slot_always(6, model.as_union_value());
    let message = builder.end_table(start);
    amboss_flat::finish(builder, message)
}
"#;

/// Where a value to write is: an expression of the value – a field, a
/// parameter – or of a reference to it, and how many `*` reach a scalar
/// through it (a reference's, a `Box`'s).
struct Place {
    code: String,
    derefs: usize,
}

impl Place {
    fn new(code: String, derefs: usize) -> Self {
        Self { code, derefs }
    }

    /// The value itself, for a scalar.
    fn value(&self) -> String {
        format!("{}{}", "*".repeat(self.derefs), self.code)
    }
}

/// The sending side of the layer: what the shell's messages reach.
pub(super) struct Writer<'w, 's> {
    schema: &'s Schema,
    layer: &'w mut Layer<'s>,
    /// The modules the sending side declares, for the clash check.
    modules: BTreeMap<String, Subject>,
}

impl<'w, 's> Writer<'w, 's> {
    pub(super) fn new(schema: &'s Schema, layer: &'w mut Layer<'s>) -> Self {
        Self {
            schema,
            layer,
            modules: BTreeMap::new(),
        }
    }

    /// The sending side: nothing when the schema has no call and no view
    /// with arguments.
    pub(super) fn emit(mut self) -> String {
        let sent = Sent::of(self.schema, &mut self.layer.problems);
        if sent.is_empty() {
            return String::new();
        }
        let mut out = "\n// What a shell sends.\n".to_string();
        if !sent.commands.is_empty() || !sent.queries.is_empty() {
            out.push_str(&MESSAGE.replace("amboss_flat", FLAT));
        }
        for structure in &sent.structs {
            out.push_str(&self.structure(structure));
        }
        for union in &sent.unions {
            out.push_str(&self.union(union));
        }
        for table in &sent.tables {
            if !sent.member_of.contains_key(table) {
                out.push_str(&self.table(table));
            }
        }
        for (model, word, message) in sent
            .commands
            .iter()
            .map(|model| (model, "event", EVENT_MESSAGE))
            .chain(
                sent.queries
                    .iter()
                    .map(|model| (model, "queries", QUERY_MESSAGE)),
            )
        {
            out.push_str(&self.calls(model, word, message));
        }
        if !sent.view_args.is_empty() {
            out.push_str(&self.view_args(&sent.view_args));
        }
        if sent.open.is_some() || sent.open_views.is_some() {
            out.push_str(&self.open(sent.open, sent.open_views));
        }
        if !sent.shell_fns.is_empty() {
            out.push_str(&self.shell_fns(&sent.shell_fns));
        }
        out
    }

    /// The shell functions: a module of `ShellFns`, a method per function –
    /// it writes the function's arguments, calls with its kind and reads
    /// its result.
    fn shell_fns(&mut self, shell_fns: &[(&'s ShellFnTables, &'s [Field])]) -> String {
        self.declare_module(SHELL_FNS, None);
        let mut out = format!(
            "\n/// The app's shell functions – pure functions of the core a shell calls\n\
             /// synchronously –, each written as the bytes of its arguments, called by\n\
             /// its kind and read from the bytes of its result.\n\
             pub mod {SHELL_FNS} {{\n    use super::*;\n{}\n    \
             impl<C, E> ShellFns<C>\n    where\n        \
             C: Fn(u16, &[u8]) -> Result<Vec<u8>, E>,\n    {{",
            SHELL_FNS_HEAD.replace("amboss_flat", FLAT)
        );
        for (index, (shell_fn, fields)) in shell_fns.iter().enumerate() {
            let function = rust_ident(&shell_fn.function.to_string());
            let table = shell_fn
                .args
                .clone()
                .unwrap_or_else(|| crate::shell_fn_args_table(&shell_fn.function));
            let returns = match &shell_fn.returns {
                Some(mapped) => self.layer.typed(mapped),
                None => "()".to_string(),
            };
            self.layer
                .check_name(&function, Subject::shell_fn(&shell_fn.function));
            let (head, places) = self.head(
                &function,
                "&self",
                fields,
                &table,
                &format!("Result<{returns}, CallError<E>>"),
            );
            let mut vars = 0;
            let args = if fields.is_empty() {
                "let __args: &[u8] = &[];\n".to_string()
            } else {
                let (statements, end) = self.table_parts(fields, &places, &table, &mut vars);
                format!(
                    "let mut __builder = {FLAT}::flatbuffers::FlatBufferBuilder::new();\n\
                     let __fbb = &mut __builder;\n{}\n\
                     let __table = {};\n\
                     let __args = &{FLAT}::finish(__builder, __table);\n",
                    statements.join("\n"),
                    end.trim()
                )
            };
            let read = match &shell_fn.returns {
                Some(_) => format!(
                    "let __result = {}::from_bytes(&__bytes).map_err(CallError::Read)?;\n\
                     Ok(__result.value)\n",
                    shell_fn.result
                ),
                None => "let _ = __bytes;\nOk(())\n".to_string(),
            };
            let body = format!(
                "{args}let __bytes = (self.0)({}, __args).map_err(CallError::Call)?;\n{read}",
                shell_fn.kind
            );
            if index > 0 {
                out.push('\n');
            }
            let _ = write!(
                out,
                "\n        /// The shell function `{}`.\n{}\n{}        }}",
                unraw(&shell_fn.function.to_string()),
                indent(&head, 8).trim_end_matches('\n'),
                indent(&body, 12)
            );
        }
        out.push_str("\n    }\n}\n");
        out
    }

    /// A union a shell sends: its enum's `write_flat` writes the member's
    /// table and hands its tag with it.
    fn union(&mut self, name: &str) -> String {
        let Some(crossing) = self.schema.get(name) else {
            return String::new();
        };
        let Shape::Union(members) = &crossing.shape else {
            return String::new();
        };
        let mut arms = String::new();
        for (index, member) in members.iter().enumerate() {
            let variant = member.variant.to_string();
            let fields = fields_of(self.schema, &member.table, &mut self.layer.problems);
            let mut vars = 0;
            let bound: Vec<String> = fields.iter().map(|_| next_var("__b", &mut vars)).collect();
            let pattern = if fields.is_empty() {
                format!("Self::{variant}")
            } else if is_positional(fields) {
                format!("Self::{variant}({})", bound.join(", "))
            } else {
                let named: Vec<String> = fields
                    .iter()
                    .zip(&bound)
                    .map(|(field, bound)| format!("{}: {bound}", rust_ident(&field.name)))
                    .collect();
                format!("Self::{variant} {{ {} }}", named.join(", "))
            };
            let places: Vec<Place> = bound
                .into_iter()
                .map(|bound| Place::new(bound, 1))
                .collect();
            let table = self.table_expr(fields, &places, &format!("{name}::{variant}"), &mut vars);
            let _ = writeln!(
                arms,
                "{pattern} => {FLAT}::UnionOffset::new({}, {}),",
                index + 1,
                table
            );
        }
        format!(
            "\nimpl {name} {{\n    \
             fn write_flat(\n        \
             &self,\n        \
             __fbb: &mut {FLAT}::flatbuffers::FlatBufferBuilder<'_>,\n    \
             ) -> {FLAT}::UnionOffset {{\n        \
             match self {{\n{}        }}\n    \
             }}\n\
             }}\n",
            indent(&arms, 12)
        )
    }

    /// A struct a shell sends: its `write_flat` puts each field at its
    /// offset of the struct's bytes.
    fn structure(&mut self, name: &str) -> String {
        let Some(layout) = struct_layout(self.schema, name) else {
            self.layer.problems.push(format!(
                "the schema holds no struct `{name}` the Rust typed layer sends"
            ));
            return String::new();
        };
        let positional = layout
            .fields
            .iter()
            .all(|field| matches!(field.member, syn::Member::Unnamed(_)));
        let mut statements = String::new();
        for (index, field) in layout.fields.iter().enumerate() {
            let member = if positional {
                index.to_string()
            } else {
                rust_ident(&field.name)
            };
            self.inline_write(
                &field.mapped,
                &format!("self.{member}"),
                field.offset,
                field.element_size,
                &format!("{name}.{}", field.name),
                &mut statements,
            );
        }
        format!(
            "\nimpl {name} {{\n    \
             fn write_flat(&self) -> {FLAT}::InlineStruct<{}, {}> {{\n        \
             let mut __s = {FLAT}::InlineStruct::zeroed();\n{statements}        \
             __s\n    \
             }}\n\
             }}\n",
            layout.size, layout.align
        )
    }

    /// The statements putting the struct's value of the mapping at `place`
    /// to the offset `at` of `__s`, one element `size` bytes.
    fn inline_write(
        &mut self,
        mapped: &Mapped,
        place: &str,
        at: usize,
        size: usize,
        owner: &str,
        statements: &mut String,
    ) {
        match mapped {
            Mapped::Scalar { scalar, width } => {
                let value = match width {
                    Width::Exact => place.to_string(),
                    Width::Usize => format!("{place} as u64"),
                    Width::Isize => format!("{place} as i64"),
                };
                let _ = writeln!(
                    statements,
                    "        __s.put::<{}>({at}, {value});",
                    scalar.rust()
                );
            }
            Mapped::Enum { repr, .. } => {
                let _ = writeln!(
                    statements,
                    "        __s.put::<{}>({at}, {place}.value());",
                    repr.rust()
                );
            }
            Mapped::Struct { .. } => {
                let _ = writeln!(
                    statements,
                    "        __s.put_struct({at}, {place}.write_flat());"
                );
            }
            Mapped::Newtype { inner, .. } => {
                self.inline_write(inner, &format!("{place}.0"), at, size, owner, statements);
            }
            Mapped::Bytes(Seq::Array { len: Some(len) }) => {
                for index in 0..*len {
                    let _ = writeln!(
                        statements,
                        "        __s.put::<u8>({}, {place}[{index}]);",
                        at + index
                    );
                }
            }
            Mapped::Seq {
                seq: Seq::Array { len: Some(len) },
                inner,
                entry: None,
            } => {
                for index in 0..*len {
                    self.inline_write(
                        inner,
                        &format!("{place}[{index}]"),
                        at + index * size,
                        size,
                        owner,
                        statements,
                    );
                }
            }
            _ => {
                self.unsendable(owner, "a value of no fixed size in a struct");
            }
        }
    }

    /// A table a shell sends: its struct's `write_flat`.
    fn table(&mut self, name: &str) -> String {
        let fields = fields_of(self.schema, name, &mut self.layer.problems);
        let positional = is_positional(fields);
        let places: Vec<Place> = fields
            .iter()
            .enumerate()
            .map(|(index, field)| {
                let member = if positional {
                    index.to_string()
                } else {
                    rust_ident(&field.name)
                };
                Place::new(format!("self.{member}"), 0)
            })
            .collect();
        let mut vars = 0;
        let (statements, end) = self.table_parts(fields, &places, name, &mut vars);
        format!(
            "\nimpl {name} {{\n    \
             fn write_flat(\n        \
             &self,\n        \
             __fbb: &mut {FLAT}::flatbuffers::FlatBufferBuilder<'_>,\n    \
             ) -> {FLAT}::TableOffset {{\n{}{}\n    }}\n}}\n",
            indent(&statements.join("\n"), 8),
            indent(&end, 8).trim_end_matches('\n')
        )
    }

    /// A model's calls of one kind: a module of a function per call,
    /// writing its message.
    fn calls(&mut self, model: &ModelCalls<'_>, word: &str, message: &str) -> String {
        if model.calls.is_empty() {
            return String::new();
        }
        let module = rust_calls_module(&model.model, word);
        self.declare_module(&module, Some(&model.model));
        let mut out = format!(
            "\n/// The {word} of `{}` a shell sends, each written as the bytes of its\n\
             /// `{message}`.\npub mod {module} {{\n    use super::*;\n",
            model.model
        );
        for call in &model.calls {
            let function = rust_ident(&call.function);
            let mut vars = 0;
            self.layer.check_name(&function, Subject::of(call.table));
            let (head, places) = self.signature(&function, call.fields, &call.table.name);
            let (statements, end) = self.table_parts(
                call.fields,
                &places,
                &format!("{}::{}", model.model, unraw(&call.function)),
                &mut vars,
            );
            let _ = write!(
                out,
                "\n    /// `{}::{}`.\n{}\n        \
                 let mut __builder = {FLAT}::flatbuffers::FlatBufferBuilder::new();\n        \
                 let __fbb = &mut __builder;\n{}        \
                 let __call = {};\n        \
                 message(__builder, __call, {}, {})\n    }}\n",
                model.model,
                unraw(&call.function),
                indent(&head, 4).trim_end_matches('\n'),
                indent(&statements.join("\n"), 8),
                indent(&end, 8).trim(),
                call.call_tag,
                call.model_tag
            );
        }
        out.push_str("}\n");
        out
    }

    /// The arguments of the views a shell pulls with arguments: a module of
    /// a function per view, writing its `ViewArgs_<View>`.
    fn view_args(&mut self, views: &[(&syn::Ident, &'s [Field])]) -> String {
        self.declare_module(VIEW_ARGS, None);
        let mut out = format!(
            "\n/// The arguments a shell pulls a view with, each written as the bytes\n\
             /// of its `ViewArgs_<View>`.\npub mod {VIEW_ARGS} {{\n    use super::*;\n"
        );
        for (view, fields) in views {
            let function = rust_ident(&view.to_string());
            let table = crate::view_args_table(view);
            let mut vars = 0;
            self.layer
                .check_name(&function, Subject::View(view.unraw().to_string()));
            let (head, places) = self.signature(&function, fields, &table);
            let (statements, end) = self.table_parts(fields, &places, &table, &mut vars);
            let _ = write!(
                out,
                "\n    /// The arguments the view `{view}` is pulled with.\n{}\n        \
                 let mut __builder = {FLAT}::flatbuffers::FlatBufferBuilder::new();\n        \
                 let __fbb = &mut __builder;\n{}        \
                 let __args = {};\n        \
                 {FLAT}::finish(__builder, __args)\n    }}\n",
                indent(&head, 4).trim_end_matches('\n'),
                indent(&statements.join("\n"), 8),
                indent(&end, 8).trim()
            );
        }
        out.push_str("}\n");
        out
    }

    /// What a shell opens the app with: a module of the function `message`,
    /// writing the `OpenMessage`, and the function `views`, writing the
    /// `OpenViews`.
    fn open(&mut self, open: Option<&[Field]>, views: Option<&[Field]>) -> String {
        self.declare_module(SHELL_OPEN, None);
        let mut out = format!(
            "\n/// What a shell opens the app with, written as bytes: its `{OPEN_MESSAGE}`\n\
             /// and the `{OPEN_VIEWS}` it names.\npub mod {SHELL_OPEN} {{\n    use super::*;\n"
        );
        let functions = [
            (
                open,
                "message",
                OPEN_MESSAGE,
                "The `OpenMessage` the runtime is opened with.",
            ),
            (
                views,
                "views",
                OPEN_VIEWS,
                "The `OpenViews` the open names: the views pulled right after the app's\n    \
                 /// state is loaded, each as a pull names it – its kind and the bytes of its\n    \
                 /// arguments –, handed back with the open's answer.",
            ),
        ];
        for (fields, function, table, what) in functions {
            let Some(fields) = fields else {
                continue;
            };
            let mut vars = 0;
            let (head, places) = self.signature(function, fields, table);
            let (statements, end) = self.table_parts(fields, &places, table, &mut vars);
            out.push_str(&format!(
                "\n    /// {what}\n{}\n        \
                 let mut __builder = {FLAT}::flatbuffers::FlatBufferBuilder::new();\n        \
                 let __fbb = &mut __builder;\n{}        \
                 let __open = {};\n        \
                 {FLAT}::finish(__builder, __open)\n    }}\n",
                indent(&head, 4).trim_end_matches('\n'),
                indent(&statements.join("\n"), 8),
                indent(&end, 8).trim()
            ));
        }
        out.push_str("}\n");
        out
    }

    /// A function's head – its parameters the fields, in their order – and
    /// the places of the parameters.
    fn signature(&mut self, function: &str, fields: &[Field], table: &str) -> (String, Vec<Place>) {
        self.head(function, "", fields, table, "Vec<u8>")
    }

    /// A function's head – after `receiver` (`&self`, or none) its
    /// parameters the fields, in their order; it returns `returns` – and
    /// the places of the parameters.
    fn head(
        &mut self,
        function: &str,
        receiver: &str,
        fields: &[Field],
        table: &str,
        returns: &str,
    ) -> (String, Vec<Place>) {
        self.layer.check_fields(table, fields);
        let parameters: Vec<String> = (!receiver.is_empty())
            .then(|| receiver.to_string())
            .into_iter()
            .chain(fields.iter().map(|field| {
                format!(
                    "{}: {}",
                    rust_ident(&field.name),
                    self.layer.typed(&field.mapped)
                )
            }))
            .collect();
        let allow = if parameters.len() > MOST_PARAMETERS {
            "#[allow(clippy::too_many_arguments, reason = \"a parameter per one of the call's\")]\n"
        } else {
            ""
        };
        let one_line = parameters.join(", ");
        let head = if function.len() + one_line.len() + returns.len() < 67 {
            format!("{allow}pub fn {function}({one_line}) -> {returns} {{")
        } else {
            format!(
                "{allow}pub fn {function}(\n{}) -> {returns} {{",
                indent(&format!("{},", parameters.join(",\n")), 4)
            )
        };
        let places = fields
            .iter()
            .map(|field| Place::new(rust_ident(&field.name), 0))
            .collect();
        (head, places)
    }

    /// The module `module` is sent from: the calls' of `model`, or one of
    /// the layer's own, which comes after them.
    fn declare_module(&mut self, module: &str, model: Option<&str>) {
        let of = match model {
            Some(model) => Subject::Model(model.to_string()),
            None => Subject::Schemas(module.to_string()),
        };
        let Some(first) = self.modules.insert(module.to_string(), of.clone()) else {
            return;
        };
        let why = format!("the Rust typed layer sends from a module `{module}` for both");
        self.layer.refused.push(match of {
            Subject::Schemas(_) => Refusal::taken(first, Language::Rust, why).beside(of),
            of => Refusal::taken(of, Language::Rust, why).beside(first),
        });
    }

    /// The statements writing a table of `fields` – each from its place –
    /// and the expression ending it: what it refers to first, then the
    /// table, a field at its voffset.
    fn table_parts(
        &mut self,
        fields: &[Field],
        places: &[Place],
        owner: &str,
        vars: &mut usize,
    ) -> (Vec<String>, String) {
        if fields.is_empty() {
            return (Vec::new(), format!("{FLAT}::empty_table(__fbb)"));
        }
        let mut statements = Vec::new();
        let mut pushes = Vec::new();
        for (field, place) in fields.iter().zip(places) {
            let at = format!("{owner}.{}", field.name);
            let prepared = self.prepare(&field.mapped, place, &at, vars);
            let var = next_var("__f", vars);
            statements.push(format!("let {var} = {prepared};"));
            pushes.push(push(field, &var, vars));
        }
        let start = next_var("__s", vars);
        statements.push(format!("let {start} = __fbb.start_table();"));
        statements.extend(pushes);
        (statements, format!("__fbb.end_table({start})"))
    }

    /// A table of `fields` as one expression.
    fn table_expr(
        &mut self,
        fields: &[Field],
        places: &[Place],
        owner: &str,
        vars: &mut usize,
    ) -> String {
        let (statements, end) = self.table_parts(fields, places, owner, vars);
        block(&statements, &end)
    }

    /// The value written for the value at `place`: a scalar, an offset, a
    /// union, or an `Option` of one for an optional field.
    fn prepare(&mut self, mapped: &Mapped, place: &Place, at: &str, vars: &mut usize) -> String {
        match mapped {
            Mapped::Scalar { width, .. } => match width {
                Width::Exact => place.value(),
                Width::Usize => format!("{} as u64", place.value()),
                Width::Isize => format!("{} as i64", place.value()),
            },
            Mapped::Enum { .. } => format!("{}.value()", place.code),
            Mapped::Table { .. } | Mapped::Union { .. } | Mapped::Worded { .. } => {
                format!("{}.write_flat(__fbb)", place.code)
            }
            Mapped::Struct { .. } => format!("{}.write_flat()", place.code),
            Mapped::Text(_) => format!("__fbb.create_string({}.as_str())", place.code),
            Mapped::Bytes(_) | Mapped::Uuid => {
                format!("__fbb.create_vector({}.as_slice())", place.code)
            }
            Mapped::Unit if place.derefs == 0 => {
                format!("{{ let () = {}; {FLAT}::empty_table(__fbb) }}", place.code)
            }
            Mapped::Unit => format!("{FLAT}::empty_table(__fbb)"),
            Mapped::Newtype { inner, .. } => {
                self.prepare(inner, &Place::new(format!("{}.0", place.code), 0), at, vars)
            }
            Mapped::Indirect { via, inner } => match via {
                Indirection::Box | Indirection::Arc | Indirection::Rc => self.prepare(
                    inner,
                    &Place::new(place.code.clone(), place.derefs + 1),
                    at,
                    vars,
                ),
                Indirection::Ref | Indirection::Cow => self.prepare(inner, place, at, vars),
            },
            Mapped::Option { inner, wrapper } => {
                let var = next_var("__x", vars);
                let item = Place::new(var.clone(), 1);
                let written = match wrapper {
                    Some(wrapper) => {
                        let fields = self.layer.table_fields(wrapper);
                        self.table_expr(fields, std::slice::from_ref(&item), at, vars)
                    }
                    None => self.prepare(inner, &item, at, vars),
                };
                format!("{}.as_ref().map(|{var}| {written})", place.code)
            }
            Mapped::Seq { seq, inner, entry } => {
                let as_slice = !matches!(seq, Seq::HashSet | Seq::BTreeSet)
                    && entry.is_none()
                    && matches!(
                        **inner,
                        Mapped::Scalar {
                            width: Width::Exact,
                            ..
                        }
                    );
                if as_slice {
                    return format!("__fbb.create_vector({}.as_slice())", place.code);
                }
                let var = next_var("__x", vars);
                let item = Place::new(var.clone(), 1);
                let element = match entry {
                    Some(entry) => {
                        let fields = self.layer.table_fields(entry);
                        self.table_expr(fields, std::slice::from_ref(&item), at, vars)
                    }
                    None => self.prepare(inner, &item, at, vars),
                };
                let iterated = if element == item.value() {
                    format!("{}.iter().copied()", place.code)
                } else {
                    format!("{}.iter().map(|{var}| {element})", place.code)
                };
                if entry.is_none() && matches!(inner.flat(), Some(FlatType::Struct(_))) {
                    // A vector of structs is one block of their bytes.
                    let list = next_var("__l", vars);
                    return block(
                        &[format!("let {list}: Vec<_> = {iterated}.collect();")],
                        &format!("{FLAT}::struct_vector(__fbb, &{list})"),
                    );
                }
                self.vector(&iterated, vars)
            }
            Mapped::Map { entry, .. } => {
                let key = next_var("__k", vars);
                let value = next_var("__v", vars);
                let fields = self.layer.table_fields(entry);
                let element = self.table_expr(
                    fields,
                    &[Place::new(key.clone(), 1), Place::new(value.clone(), 1)],
                    at,
                    vars,
                );
                self.vector(
                    &format!("{}.iter().map(|({key}, {value})| {element})", place.code),
                    vars,
                )
            }
            Mapped::Tuple { name, items } => {
                let fields = self.layer.table_fields(name);
                let places: Vec<Place> = (0..items.len())
                    .map(|index| Place::new(format!("{}.{index}", place.code), 0))
                    .collect();
                self.table_expr(fields, &places, at, vars)
            }
            Mapped::Absent => self.unsendable(at, "a type without values"),
        }
    }

    /// The vector of what `iterated` yields, each written into a list first.
    fn vector(&mut self, iterated: &str, vars: &mut usize) -> String {
        let list = next_var("__l", vars);
        block(
            &[format!("let {list}: Vec<_> = {iterated}.collect();")],
            &format!("__fbb.create_vector(&{list})"),
        )
    }

    /// A value the layer cannot write where it found it: a problem, the
    /// mapping and the layer disagreeing.
    fn unsendable(&mut self, at: &str, what: &str) -> String {
        self.layer.problems.push(format!(
            "`{at}`: the Rust typed layer cannot send {what} here"
        ));
        "unreachable!()".to_string()
    }
}

/// The statement pushing the prepared field `var` into its table's slot,
/// as the core's writer pushes it.
fn push(field: &Field, var: &str, vars: &mut usize) -> String {
    let voffset = field.voffset();
    let optional = field.mapped.is_optional();
    match &field.flat {
        FlatType::Scalar(scalar) | FlatType::Enum(_, scalar) => format!(
            "__fbb.push_slot::<{}>({voffset}, {var}, {});",
            scalar.rust(),
            scalar_default(*scalar)
        ),
        FlatType::Union(_) => {
            let type_voffset = field.type_voffset();
            if optional {
                let union = next_var("__u", vars);
                format!(
                    "if let Some({union}) = {var} {{\n    \
                     __fbb.push_slot::<u8>({type_voffset}, {union}.tag, 0);\n    \
                     __fbb.push_slot_always({voffset}, {union}.value);\n\
                     }}"
                )
            } else {
                format!(
                    "__fbb.push_slot::<u8>({type_voffset}, {var}.tag, 0);\n\
                     __fbb.push_slot_always({voffset}, {var}.value);"
                )
            }
        }
        FlatType::Struct(_) if optional => {
            let bytes = next_var("__o", vars);
            format!(
                "if let Some({bytes}) = {var} {{\n    \
                 {FLAT}::push_struct(__fbb, {voffset}, {bytes});\n\
                 }}"
            )
        }
        FlatType::Struct(_) => format!("{FLAT}::push_struct(__fbb, {voffset}, {var});"),
        _ if optional => {
            let offset = next_var("__o", vars);
            format!(
                "if let Some({offset}) = {var} {{\n    \
                 __fbb.push_slot_always({voffset}, {offset});\n\
                 }}"
            )
        }
        _ => format!("__fbb.push_slot_always({voffset}, {var});"),
    }
}

/// A block of the statements and the expression ending it; the
/// expression alone when there is no statement.
fn block(statements: &[String], end: &str) -> String {
    if statements.is_empty() {
        return end.to_string();
    }
    format!(
        "{{\n{}{}}}",
        indent(&statements.join("\n"), 4),
        indent(end, 4)
    )
}

/// The code, each line indented by `by` and ending its line.
fn indent(code: &str, by: usize) -> String {
    let pad = " ".repeat(by);
    code.lines()
        .map(|line| {
            if line.is_empty() {
                "\n".to_string()
            } else {
                format!("{pad}{line}\n")
            }
        })
        .collect()
}
