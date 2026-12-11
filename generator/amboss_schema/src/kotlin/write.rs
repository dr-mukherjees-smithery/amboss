//! What a shell sends, written by the Kotlin typed layer: its commands and
//! queries as the bytes of an `EventMessage` / `QueryMessage`, and the
//! arguments it pulls a view with as a `ViewArgs_<View>`, each from the
//! layer's values, through the Java runtime's `FlatBufferBuilder`.
//!
//! | schema | Kotlin a shell sends |
//! |---|---|
//! | a model's commands (queries) | `object <Model>Event` (`<Model>Queries`), a function per command returning the message's bytes, a parameter per field – an `Option`'s `null` by default |
//! | a view's arguments | `object ViewArgs`, a function per view with parameters |
//! | the open message, the views named at the open | `object ShellOpen`, a function `message` writing the `OpenMessage` and a function `views` writing the `OpenViews` |
//! | the shell functions | `class ShellFns(call: ShellCall)`, a function per shell function – it writes the arguments, calls with the function's kind and reads the result |
//! | table, struct, union, newtype, enum, scalar, string, bytes, `Option`, list, set, map, tuple, `()` | the classes and types the layer reads – a value read can be sent as it is; a struct written inline by `_put<Struct>`, aligned and its fields from the last, each padded to its offset, an array's length checked |
//!
//! A value is written at its field's slot, as the Rust reader reads it: a
//! reference the Rust writer always writes is always written, an `Option`
//! absent for `null`, a scalar written even where it is the default (as
//! the Dart layer writes it). A set's elements and a map's entries are
//! written in the order the collection hands them, unsorted: the core reads
//! them into a set or a map of its own, and nothing compares or digests the
//! bytes a shell sends – the core sorts what it writes, for the digest of a
//! view's bytes. So equal content may write other bytes.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use syn::ext::IdentExt as _;

use super::names::{kotlin_field, kotlin_type};
use super::{ANY_MEMBERS, Layer, indent, scalar_size};
use crate::crossing::{Field, Shape, StructField};
use crate::mapping::{Mapped, Scalar, Seq, UNIT};
use crate::refusal::{Language, Refusal, Subject};
use crate::walk::{
    ModelCalls, Sent, fields_of, next_var, origin_doc, seen_through, struct_layout, table_slots,
};
use crate::{EVENT_MESSAGE, OPEN_MESSAGE, OPEN_VIEWS, QUERY_MESSAGE, Schema, ShellFnTables};

/// The object of the arguments a shell pulls the views with.
const VIEW_ARGS: &str = "ViewArgs";

/// The object of what a shell opens the app with.
const SHELL_OPEN: &str = "ShellOpen";

/// The class of the shell functions, and the interface of the call it is
/// made over.
const SHELL_FNS: &str = "ShellFns";
const SHELL_CALL: &str = "ShellCall";

/// The file-private helpers the sending side writes with.
const HELPERS: &str = r#"
/**
 * A builder writing every value at its slot, a default one too, as the Dart
 * layer writes it.
 */
private fun _builder(size: kotlin.Int = 1024): com.google.flatbuffers.FlatBufferBuilder =
    com.google.flatbuffers.FlatBufferBuilder(size).forceDefaults(true)

/** The vector of the tables (or strings) [pack] writes, one per item: each written before the vector. */
private inline fun <A> _tables(
    b: com.google.flatbuffers.FlatBufferBuilder,
    items: kotlin.collections.List<A>,
    pack: (A) -> kotlin.Int,
): kotlin.Int {
    val offsets = kotlin.IntArray(items.size)
    for (index in items.indices) offsets[index] = pack(items[index])
    return b.createVectorOfTables(offsets)
}

/** The vector of scalars of [size] bytes each, which [add] adds: the last first, as a vector is built. */
private inline fun <A> _scalars(
    b: com.google.flatbuffers.FlatBufferBuilder,
    size: kotlin.Int,
    items: kotlin.collections.List<A>,
    add: (A) -> kotlin.Unit,
): kotlin.Int {
    b.startVector(size, items.size, size)
    for (index in items.indices.reversed()) add(items[index])
    return b.endVector()
}

/**
 * The vector of the structs [put] writes inline, [size] bytes each aligned
 * to [align]: the last first, as a vector is built.
 */
private inline fun <A> _structs(
    b: com.google.flatbuffers.FlatBufferBuilder,
    size: kotlin.Int,
    align: kotlin.Int,
    items: kotlin.collections.List<A>,
    put: (A) -> kotlin.Unit,
): kotlin.Int {
    b.startVector(size, items.size, align)
    for (index in items.indices.reversed()) put(items[index])
    return b.endVector()
}

/**
 * An `EventMessage` (a `QueryMessage`) around the call's table [call]:
 * the model's table holding it as the member [callTag] of the model's
 * union, the message holding that as the member [modelTag].
 */
private fun _message(
    b: com.google.flatbuffers.FlatBufferBuilder,
    call: kotlin.Int,
    callTag: kotlin.Int,
    modelTag: kotlin.Int,
): kotlin.ByteArray {
    b.startTable(2)
    b.addByte(0, callTag.toByte(), 0)
    b.addOffset(1, call, 0)
    val model = b.endTable()
    b.startTable(2)
    b.addByte(0, modelTag.toByte(), 0)
    b.addOffset(1, model, 0)
    b.finish(b.endTable())
    return b.sizedByteArray()
}
"#;

/// The sending side of the layer: what the shell's messages reach.
pub(super) struct Writer<'w, 's> {
    schema: &'s Schema,
    layer: &'w mut Layer<'s>,
    /// Every object name of the sending side, for the clash check.
    names: BTreeSet<String>,
}

impl<'w, 's> Writer<'w, 's> {
    pub(super) fn new(schema: &'s Schema, layer: &'w mut Layer<'s>) -> Self {
        Self {
            schema,
            layer,
            names: BTreeSet::new(),
        }
    }

    /// The sending side: nothing when the schema has no call and no view
    /// with arguments.
    pub(super) fn emit(mut self) -> String {
        let sent = Sent::of(self.schema, &mut self.layer.problems);
        if sent.is_empty() {
            return String::new();
        }
        let mut out = format!("\n// What a shell sends.\n{HELPERS}");
        for structure in &sent.structs {
            out.push_str(&self.structure(structure));
        }
        for union in &sent.unions {
            out.push_str(&self.union(union));
        }
        for table in &sent.tables {
            out.push_str(&self.table(table));
        }
        for helper in &sent.helpers {
            out.push_str(&self.helper(helper));
        }
        for (model, word) in sent
            .commands
            .iter()
            .map(|model| (model, "Event"))
            .chain(sent.queries.iter().map(|model| (model, "Queries")))
        {
            out.push_str(&self.call_object(model, word));
        }
        if !sent.view_args.is_empty() {
            out.push_str(&self.view_args_object(&sent.view_args));
        }
        if sent.open.is_some() || sent.open_views.is_some() {
            out.push_str(&self.open_object(sent.open, sent.open_views));
        }
        if !sent.shell_fns.is_empty() {
            out.push_str(&self.shell_fns_class(&sent.shell_fns));
        }
        self.check_names();
        out
    }

    /// A union's writer: the member's table written, handed with its tag.
    fn union(&mut self, name: &str) -> String {
        let Some(crossing) = self.schema.get(name) else {
            return String::new();
        };
        let Shape::Union(members) = &crossing.shape else {
            return String::new();
        };
        let mut out = format!(
            "\n/** Writes {} The member's tag and its table. */\n\
             private fun {}(\n    \
             _b: com.google.flatbuffers.FlatBufferBuilder,\n    \
             value: {},\n\
             ): kotlin.Pair<kotlin.Int, kotlin.Int> =\n    \
             when (value) {{\n",
            origin_doc(&crossing.origin),
            packer(name),
            kotlin_type(name)
        );
        for (index, member) in members.iter().enumerate() {
            let _ = writeln!(
                out,
                "        is {} -> kotlin.Pair({}, {}(_b, value))",
                kotlin_type(&member.table),
                index + 1,
                packer(&member.table)
            );
        }
        out.push_str("    }\n");
        out
    }

    /// A table's writer: its fields from the value's properties.
    fn table(&mut self, name: &str) -> String {
        let Some(crossing) = self.schema.get(name) else {
            return String::new();
        };
        let Shape::Table(fields) = &crossing.shape else {
            return String::new();
        };
        let values: Vec<String> = fields
            .iter()
            .map(|field| format!("value.{}", kotlin_field(&field.name)))
            .collect();
        let body = self.body(fields, &values, name);
        format!(
            "\n/** Writes {} */\n\
             private fun {}(\n    \
             _b: com.google.flatbuffers.FlatBufferBuilder,\n    \
             value: {},\n\
             ): kotlin.Int {{\n{}    return _b.endTable()\n}}\n",
            origin_doc(&crossing.origin),
            packer(name),
            kotlin_type(name),
            indent(&body.join("\n"), 4)
        )
    }

    /// A struct's writer: the struct inline – aligned, its fields from the
    /// last, each padded to its offset –, its offset returned.
    fn structure(&mut self, name: &str) -> String {
        let Some(crossing) = self.schema.get(name) else {
            return String::new();
        };
        let Some(layout) = struct_layout(self.schema, name) else {
            return String::new();
        };
        let mut checks = Vec::new();
        let mut parts = Vec::new();
        for field in &layout.fields {
            let place = format!("value.{}", kotlin_field(&field.name));
            self.inline_parts(
                field,
                &field.mapped,
                &place,
                field.offset,
                &format!("{name}.{}", field.name),
                &mut checks,
                &mut parts,
            );
        }
        let mut statements = checks;
        statements.push(format!("_b.prep({}, {})", layout.align, layout.size));
        let mut end = layout.size;
        for (offset, size, put) in parts.iter().rev() {
            let gap = end.saturating_sub(offset + size);
            if gap > 0 {
                statements.push(format!("_b.pad({gap})"));
            }
            statements.push(put.clone());
            end = *offset;
        }
        statements.push("return _b.offset()".to_string());
        format!(
            "\n/** Writes {} inline. */\n\
             private fun {}(\n    \
             _b: com.google.flatbuffers.FlatBufferBuilder,\n    \
             value: {},\n\
             ): kotlin.Int {{\n{}}}\n",
            origin_doc(&crossing.origin),
            putter(name),
            kotlin_type(name),
            indent(&statements.join("\n"), 4)
        )
    }

    /// The puts of a struct's value of the mapping at `place`, each with
    /// its offset and its size, in the struct's order; an array's length
    /// checked first.
    #[allow(
        clippy::too_many_arguments,
        reason = "the struct's field, its place and the lists"
    )]
    fn inline_parts(
        &mut self,
        field: &StructField,
        mapped: &Mapped,
        place: &str,
        offset: usize,
        at: &str,
        checks: &mut Vec<String>,
        parts: &mut Vec<(usize, usize, String)>,
    ) {
        let quoted = super::kotlin_string(at);
        match mapped {
            Mapped::Scalar { scalar, .. } => parts.push((
                offset,
                scalar.size(),
                format!(
                    "_b.put{}({})",
                    scalar_method(*scalar),
                    to_java(*scalar, place)
                ),
            )),
            Mapped::Enum { repr, .. } => parts.push((
                offset,
                repr.size(),
                format!(
                    "_b.put{}({})",
                    scalar_method(*repr),
                    to_java(*repr, &format!("{place}.value"))
                ),
            )),
            Mapped::Struct { ident } => parts.push((
                offset,
                field.element_size,
                format!("{}(_b, {place})", putter(&ident.to_string())),
            )),
            Mapped::Newtype { inner, .. } => self.inline_parts(
                field,
                inner,
                &format!("{place}.value"),
                offset,
                at,
                checks,
                parts,
            ),
            Mapped::Bytes(Seq::Array { len: Some(len) }) => {
                checks.push(format!(
                    "kotlin.require({place}.size == {len}) {{ \"{quoted} holds {len} values\" }}"
                ));
                for index in 0..*len {
                    parts.push((offset + index, 1, format!("_b.putByte({place}[{index}])")));
                }
            }
            Mapped::Seq {
                seq: Seq::Array { len: Some(len) },
                inner,
                entry: None,
            } => {
                checks.push(format!(
                    "kotlin.require({place}.size == {len}) {{ \"{quoted} holds {len} values\" }}"
                ));
                for index in 0..*len {
                    self.inline_parts(
                        field,
                        inner,
                        &format!("{place}[{index}]"),
                        offset + index * field.element_size,
                        at,
                        checks,
                        parts,
                    );
                }
            }
            _ => {
                self.unsendable(at, "a value of no fixed size in a struct");
            }
        }
    }

    /// A helper table's writer: its fields as parameters, in their order.
    fn helper(&mut self, name: &str) -> String {
        let fields = fields_of(self.schema, name, &mut self.layer.problems);
        let mut parameters = vec!["_b: com.google.flatbuffers.FlatBufferBuilder".to_string()];
        for field in fields {
            let tipe = self.layer.typed(&field.mapped);
            parameters.push(format!("{}: {tipe}", kotlin_field(&field.name)));
        }
        let values: Vec<String> = fields
            .iter()
            .map(|field| kotlin_field(&field.name))
            .collect();
        let body = self.body(fields, &values, name);
        format!(
            "\nprivate fun {}(\n{}): kotlin.Int {{\n{}    return _b.endTable()\n}}\n",
            packer(name),
            indent(
                &parameters
                    .iter()
                    .map(|parameter| format!("{parameter},"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                4
            ),
            indent(&body.join("\n"), 4)
        )
    }

    /// A model's calls of one kind: a function per call, writing its
    /// message.
    fn call_object(&mut self, model: &ModelCalls<'_>, word: &str) -> String {
        let object = kotlin_type(&format!("{}{word}", model.model));
        self.names.insert(object.clone());
        let (what, message) = match word {
            "Event" => ("events of", EVENT_MESSAGE),
            _ => ("queries of", QUERY_MESSAGE),
        };
        let mut out = format!(
            "\n/**\n * The {what} `{}` a shell sends, each written as the bytes of its\n \
             * `{message}`.\n */\nobject {object} {{",
            model.model
        );
        let mut functions = Vec::new();
        for call in &model.calls {
            let function = kotlin_field(&call.function);
            functions.push((function.clone(), Subject::of(call.table)));
            let parameters = self.parameters(call.fields);
            let values: Vec<String> = call
                .fields
                .iter()
                .map(|field| kotlin_field(&field.name))
                .collect();
            let body = self.body(call.fields, &values, &call.table.name);
            let _ = write!(
                out,
                "\n    /** `{}::{}`. */\n    fun {function}({parameters}): kotlin.ByteArray {{\n        \
                 val _b = _builder()\n{}        \
                 return _message(_b, _b.endTable(), {}, {})\n    }}\n",
                model.model,
                call.function,
                indent(&body.join("\n"), 8),
                call.call_tag,
                call.model_tag
            );
        }
        self.check_functions(functions);
        out.push_str("}\n");
        out
    }

    /// The arguments of the views a shell pulls with arguments: a function
    /// per view, writing its `ViewArgs_<View>`.
    fn view_args_object(&mut self, views: &[(&syn::Ident, &'s [Field])]) -> String {
        self.names.insert(VIEW_ARGS.to_string());
        let mut out = format!(
            "\n/**\n * The arguments a shell pulls a view with, each written as the bytes\n \
             * of its `ViewArgs_<View>`.\n */\nobject {VIEW_ARGS} {{"
        );
        let mut functions = Vec::new();
        for (view, fields) in views {
            let function = kotlin_field(&view.to_string());
            functions.push((function.clone(), Subject::View(view.unraw().to_string())));
            let parameters = self.parameters(fields);
            let values: Vec<String> = fields
                .iter()
                .map(|field| kotlin_field(&field.name))
                .collect();
            let body = self.body(fields, &values, &crate::view_args_table(view));
            let _ = write!(
                out,
                "\n    /** The arguments the view `{view}` is pulled with. */\n    \
                 fun {function}({parameters}): kotlin.ByteArray {{\n        \
                 val _b = _builder()\n{}        \
                 _b.finish(_b.endTable())\n        \
                 return _b.sizedByteArray()\n    }}\n",
                indent(&body.join("\n"), 8)
            );
        }
        self.check_functions(functions);
        out.push_str("}\n");
        out
    }

    /// What a shell opens the app with: a function `message` writing the
    /// `OpenMessage`, a function `views` writing the `OpenViews`.
    fn open_object(&mut self, open: Option<&[Field]>, views: Option<&[Field]>) -> String {
        self.names.insert(SHELL_OPEN.to_string());
        let mut out = format!(
            "\n/** What a shell opens the app with, written as bytes: its `{OPEN_MESSAGE}` and the `{OPEN_VIEWS}` it names. */\n\
             object {SHELL_OPEN} {{"
        );
        let functions = [
            (
                open,
                "message",
                OPEN_MESSAGE,
                "/** The `OpenMessage` the runtime is opened with. */",
            ),
            (
                views,
                "views",
                OPEN_VIEWS,
                "/**\n     \
                 * The `OpenViews` the open names: the views pulled right after the app's\n     \
                 * state is loaded, each as a pull names it – its kind and the bytes of its\n     \
                 * arguments –, handed back with the open's answer.\n     \
                 */",
            ),
        ];
        for (fields, function, table, what) in functions {
            let Some(fields) = fields else {
                continue;
            };
            let parameters = self.parameters(fields);
            let values: Vec<String> = fields
                .iter()
                .map(|field| kotlin_field(&field.name))
                .collect();
            let body = self.body(fields, &values, table);
            out.push_str(&format!(
                "\n    {what}\n    \
                 fun {function}({parameters}): kotlin.ByteArray {{\n        \
                 val _b = _builder()\n{}        \
                 _b.finish(_b.endTable())\n        \
                 return _b.sizedByteArray()\n    }}\n",
                indent(&body.join("\n"), 8)
            ));
        }
        out.push_str("}\n");
        out
    }

    /// The shell functions: a class over the call, a function per shell
    /// function – it writes the function's arguments, calls with its kind
    /// and reads its result.
    fn shell_fns_class(&mut self, shell_fns: &[(&'s ShellFnTables, &'s [Field])]) -> String {
        self.names.insert(SHELL_FNS.to_string());
        self.names.insert(SHELL_CALL.to_string());
        let mut out = format!(
            "\n/**\n * A shell function's call: the function's kind and the bytes of its\n \
             * arguments in, the bytes of its result out – the transport's synchronous\n \
             * call.\n */\n\
             fun interface {SHELL_CALL} {{\n    \
             fun call(kind: kotlin.Int, args: kotlin.ByteArray): kotlin.ByteArray\n}}\n\
             \n/**\n * The app's shell functions – pure functions of the core a shell calls\n \
             * synchronously –, each written as the bytes of its arguments, called by\n \
             * its kind and read from the bytes of its result.\n */\n\
             class {SHELL_FNS}(private val _call: {SHELL_CALL}) {{"
        );
        let mut functions = Vec::new();
        for (shell_fn, fields) in shell_fns {
            let function = kotlin_field(&shell_fn.function.to_string());
            functions.push((function.clone(), Subject::shell_fn(&shell_fn.function)));
            let parameters = self.parameters(fields);
            let returns = match &shell_fn.returns {
                Some(mapped) => format!(": {}", self.layer.typed(mapped)),
                None => String::new(),
            };
            let args = if fields.is_empty() {
                "        val _args = kotlin.ByteArray(0)\n".to_string()
            } else {
                let values: Vec<String> = fields
                    .iter()
                    .map(|field| kotlin_field(&field.name))
                    .collect();
                let table = shell_fn.args.clone().unwrap_or_default();
                let body = self.body(fields, &values, &table);
                format!(
                    "        val _b = _builder()\n{}        \
                     _b.finish(_b.endTable())\n        \
                     val _args = _b.sizedByteArray()\n",
                    indent(&body.join("\n"), 8)
                )
            };
            let call = format!("_call.call({}, _args)", shell_fn.kind);
            let end = match &shell_fn.returns {
                Some(_) => format!(
                    "return {}.fromBytes({call}).value",
                    kotlin_type(&shell_fn.result)
                ),
                None => call,
            };
            let _ = write!(
                out,
                "\n    /** The shell function `{}`. */\n    \
                 fun {function}({parameters}){returns} {{\n{args}        {end}\n    }}\n",
                shell_fn.function
            );
        }
        self.check_functions(functions);
        out.push_str("}\n");
        out
    }

    /// A call's parameters: one per field, an `Option`'s `null` by default.
    fn parameters(&mut self, fields: &[Field]) -> String {
        fields
            .iter()
            .map(|field| {
                let tipe = self.layer.typed(&field.mapped);
                let default = if field.mapped.is_optional() {
                    " = null"
                } else {
                    ""
                };
                format!("{}: {tipe}{default}", kotlin_field(&field.name))
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The statements writing a table of `fields`, each from its value in
    /// `values`, up to its `endTable`: what it refers to first, then the
    /// table – a field at its slot.
    fn body(&mut self, fields: &[Field], values: &[String], owner: &str) -> Vec<String> {
        let mut vars = 0;
        let mut before = Vec::new();
        let mut adds = Vec::new();
        for (field, value) in fields.iter().zip(values) {
            let at = format!("{owner}.{}", field.name);
            self.field(field, value, &at, &mut vars, &mut before, &mut adds);
        }
        before.push(format!("_b.startTable({})", table_slots(fields)));
        before.extend(adds);
        before
    }

    /// The statements writing one field: what it refers to into `before`,
    /// its slot's into `adds`.
    fn field(
        &mut self,
        field: &Field,
        value: &str,
        at: &str,
        vars: &mut usize,
        before: &mut Vec<String>,
        adds: &mut Vec<String>,
    ) {
        let slot = field.slot;
        let (mapped, value) = seen_through(&field.mapped, value.to_string());
        match mapped {
            Mapped::Scalar { scalar, .. } => adds.push(add_scalar(*scalar, slot, &value)),
            Mapped::Enum { repr, .. } => {
                adds.push(add_scalar(*repr, slot, &format!("{value}.value")));
            }
            Mapped::Struct { ident } => adds.push(format!(
                "_b.addStruct({slot}, {}(_b, {value}), 0)",
                putter(&ident.to_string())
            )),
            Mapped::Union { ident } | Mapped::Worded { phrase: ident, .. } => {
                let union = next_var("_u", vars);
                before.push(format!(
                    "val {union} = {}(_b, {value})",
                    packer(&ident.to_string())
                ));
                adds.push(format!("_b.addByte({slot}, {union}.first.toByte(), 0)"));
                adds.push(format!("_b.addOffset({}, {union}.second, 0)", slot + 1));
            }
            Mapped::Option { inner, wrapper } => {
                let var = next_var("_v", vars);
                let (inner, inner_value) = seen_through(inner, var.clone());
                match (wrapper, inner) {
                    (Some(wrapper), _) => {
                        let offset = next_var("_o", vars);
                        before.push(format!(
                            "val {offset} = {value}?.let {{ {var} -> {}(_b, {var}) }}",
                            packer(wrapper)
                        ));
                        adds.push(format!(
                            "if ({offset} != null) _b.addOffset({slot}, {offset}, 0)"
                        ));
                    }
                    (None, Mapped::Struct { ident }) => adds.push(format!(
                        "{value}?.let {{ {var} -> _b.addStruct({slot}, {}(_b, {inner_value}), 0) }}",
                        putter(&ident.to_string())
                    )),
                    (None, Mapped::Union { ident } | Mapped::Worded { phrase: ident, .. }) => {
                        let union = next_var("_u", vars);
                        before.push(format!(
                            "val {union} = {value}?.let {{ {var} -> {}(_b, {inner_value}) }}",
                            packer(&ident.to_string())
                        ));
                        adds.push(format!(
                            "if ({union} != null) {{ _b.addByte({slot}, {union}.first.toByte(), 0); \
                             _b.addOffset({}, {union}.second, 0) }}",
                            slot + 1
                        ));
                    }
                    (None, inner) => {
                        let offset = next_var("_o", vars);
                        let written = self.offset(inner, &inner_value, at, vars);
                        before.push(format!(
                            "val {offset} = {value}?.let {{ {var} -> {written} }}"
                        ));
                        adds.push(format!(
                            "if ({offset} != null) _b.addOffset({slot}, {offset}, 0)"
                        ));
                    }
                }
            }
            Mapped::Absent => {
                self.unsendable(at, "a type without values");
            }
            _ => {
                let offset = next_var("_o", vars);
                let written = self.offset(mapped, &value, at, vars);
                before.push(format!("val {offset} = {written}"));
                adds.push(format!("_b.addOffset({slot}, {offset}, 0)"));
            }
        }
    }

    /// The expression writing what a reference of the mapping refers to –
    /// a string, bytes, a table, a vector – and handing its offset.
    fn offset(&mut self, mapped: &Mapped, value: &str, at: &str, vars: &mut usize) -> String {
        let (mapped, value) = seen_through(mapped, value.to_string());
        match mapped {
            Mapped::Text(_) => format!("_b.createString({value})"),
            Mapped::Bytes(_) | Mapped::Uuid => format!("_b.createByteVector({value})"),
            Mapped::Table { ident } => format!("{}(_b, {value})", packer(&ident.to_string())),
            Mapped::Unit => format!("{}(_b)", packer(UNIT)),
            Mapped::Tuple { name, items } => {
                let parts: Vec<String> = (0..items.len())
                    .map(|index| format!("{value}.{}", kotlin_field(&format!("field{index}"))))
                    .collect();
                format!("{}(_b, {})", packer(name), parts.join(", "))
            }
            Mapped::Seq { seq, inner, entry } => {
                let elements = match seq {
                    Seq::HashSet | Seq::BTreeSet => format!("{value}.toList()"),
                    _ => value.clone(),
                };
                let element = next_var("_e", vars);
                if let Some(entry) = entry {
                    return format!(
                        "_tables(_b, {elements}) {{ {element} -> {}(_b, {element}) }}",
                        packer(entry)
                    );
                }
                let (inner, item) = seen_through(inner, element.clone());
                match inner {
                    Mapped::Scalar { scalar, .. } => format!(
                        "_scalars(_b, {}, {elements}) {{ {element} -> _b.add{}({}) }}",
                        scalar_size(*scalar),
                        scalar_method(*scalar),
                        to_java(*scalar, &item)
                    ),
                    Mapped::Enum { repr, .. } => format!(
                        "_scalars(_b, {}, {elements}) {{ {element} -> _b.add{}({}) }}",
                        scalar_size(*repr),
                        scalar_method(*repr),
                        to_java(*repr, &format!("{item}.value"))
                    ),
                    Mapped::Text(_) => format!(
                        "_tables(_b, {elements}) {{ {element} -> _b.createString({item}) }}"
                    ),
                    Mapped::Table { ident } => format!(
                        "_tables(_b, {elements}) {{ {element} -> {}(_b, {item}) }}",
                        packer(&ident.to_string())
                    ),
                    Mapped::Struct { ident } => {
                        let name = ident.to_string();
                        let Some(layout) = struct_layout(self.schema, &name) else {
                            return self.unsendable(at, "a struct the schema lacks");
                        };
                        format!(
                            "_structs(_b, {}, {}, {elements}) {{ {element} -> {}(_b, {item}) }}",
                            layout.size,
                            layout.align,
                            putter(&name)
                        )
                    }
                    _ => self.unsendable(at, "an element no vector holds"),
                }
            }
            Mapped::Map { entry, .. } => {
                let entries = next_var("_e", vars);
                format!(
                    "_tables(_b, {value}.entries.toList()) {{ {entries} -> \
                     {}(_b, {entries}.key, {entries}.value) }}",
                    packer(entry)
                )
            }
            Mapped::Scalar { .. }
            | Mapped::Enum { .. }
            | Mapped::Struct { .. }
            | Mapped::Union { .. }
            | Mapped::Worded { .. }
            | Mapped::Option { .. } => {
                self.unsendable(at, "a value in a table's slot as a reference")
            }
            Mapped::Absent => self.unsendable(at, "a type without values"),
            Mapped::Newtype { .. } | Mapped::Indirect { .. } => {
                self.unsendable(at, "a newtype seen through")
            }
        }
    }

    /// A value the layer cannot write where it found it: a problem, the
    /// mapping and the layer disagreeing.
    fn unsendable(&mut self, at: &str, what: &str) -> String {
        self.layer.problems.push(format!(
            "`{at}`: the Kotlin typed layer cannot send {what} here"
        ));
        "kotlin.TODO()".to_string()
    }

    /// An object's functions: no two alike, no member of `Any`, none of the
    /// layer's own (a keyword is in backticks, [`kotlin_field`]).
    fn check_functions(&mut self, functions: Vec<(String, Subject)>) {
        for (function, subject) in &functions {
            if ANY_MEMBERS.contains(&function.as_str()) {
                self.layer.refused.push(Refusal::reserved(
                    subject.clone(),
                    Language::Kotlin,
                    format!("every Kotlin object has a member `{function}`"),
                ));
            }
        }
        self.layer.check_properties(functions);
    }

    /// The sending side's object names take no name of the reading side.
    fn check_names(&mut self) {
        let read: BTreeSet<String> = self
            .schema
            .types
            .iter()
            .map(|crossing| kotlin_type(&crossing.name))
            .chain(self.layer.newtypes.keys().map(|name| kotlin_type(name)))
            .collect();
        for name in self.names.intersection(&read) {
            let subject = Subject::of_type(self.schema, |tipe| kotlin_type(tipe) == *name);
            self.layer.refused.push(Refusal::taken(
                subject.unwrap_or_else(|| Subject::Newtype(name.clone())),
                Language::Kotlin,
                format!("the Kotlin typed layer sends through `{name}`"),
            ));
        }
    }
}

/// The layer's function writing the schema type `name`.
fn packer(name: &str) -> String {
    format!("_pack{}", kotlin_type(name))
}

/// The layer's function writing the schema's struct `name` inline.
fn putter(name: &str) -> String {
    format!("_put{}", kotlin_type(name))
}

/// The statement adding the scalar `value` at `slot`.
fn add_scalar(scalar: Scalar, slot: u16, value: &str) -> String {
    let default = match scalar {
        Scalar::Bool => "false",
        Scalar::F32 | Scalar::F64 => "0.0",
        _ => "0",
    };
    format!(
        "_b.add{}({slot}, {}, {default})",
        scalar_method(scalar),
        to_java(scalar, value)
    )
}

/// `value` as the Java runtime takes the scalar: an unsigned one as the
/// signed type of its width, its bits kept.
fn to_java(scalar: Scalar, value: &str) -> String {
    match scalar {
        Scalar::U8 => format!("{value}.toByte()"),
        Scalar::U16 => format!("{value}.toShort()"),
        Scalar::U32 => format!("{value}.toInt()"),
        Scalar::U64 => format!("{value}.toLong()"),
        Scalar::Bool
        | Scalar::I8
        | Scalar::I16
        | Scalar::I32
        | Scalar::I64
        | Scalar::F32
        | Scalar::F64 => value.to_string(),
    }
}

/// The `FlatBufferBuilder`'s name for a scalar: `addInt`, `addLong`.
fn scalar_method(scalar: Scalar) -> &'static str {
    match scalar {
        Scalar::Bool => "Boolean",
        Scalar::U8 | Scalar::I8 => "Byte",
        Scalar::U16 | Scalar::I16 => "Short",
        Scalar::U32 | Scalar::I32 => "Int",
        Scalar::U64 | Scalar::I64 => "Long",
        Scalar::F32 => "Float",
        Scalar::F64 => "Double",
    }
}
