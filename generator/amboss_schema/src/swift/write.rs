//! What a shell sends, written by the Swift typed layer: its commands and
//! queries as the bytes of an `EventMessage` / `QueryMessage`, and the
//! arguments it pulls a view with as a `ViewArgs_<View>`, each from the
//! layer's values, through FlatBuffers' `FlatBufferBuilder`.
//!
//! | schema | Swift a shell sends |
//! |---|---|
//! | a model's commands (queries) | `public enum <Model>Event` (`<Model>Queries`), a static function per command returning the message's bytes, its parameters labelled |
//! | a view's arguments | `public enum ViewArgs`, a static function per view with parameters |
//! | the open message, the views named at the open | `public enum ShellOpen`, a static `message` writing the `OpenMessage` and a static `views` writing the `OpenViews` |
//! | the shell functions | `public struct ShellFns` over a `ShellCall`, a function per shell function – it writes the arguments, calls with the function's kind and reads the result |
//! | table, union, tuple, `()` | the type the layer reads, a `_pack` of its own where a message holds it |
//! | struct | the type the layer reads, written inline as flatc's struct (`__flat`, flatc's memberwise `init`; an enum it holds as flatc's case; an array's length checked where the value is made, by its `init`) |
//! | enum, newtype, scalar, string, bytes, `Option`, list, set, map | as the layer reads them |
//!
//! A value is written at its field's voffset, as the Rust reader reads it:
//! a scalar always, as the Rust writer writes it, a reference the Rust
//! writer always writes always, an `Option` absent for `nil`. A set's
//! elements and a map's entries are written in the order the `Set` and the
//! `Dictionary` hand them, unsorted: the core reads them into a set or a
//! map of its own, and nothing compares or digests the bytes a shell sends
//! – the core sorts what it writes, for the digest of a view's bytes. So
//! equal content may write other bytes. What a table refers to is written
//! before the table, a vector's elements each into a list first: the
//! builder is one value, and Swift allows one access to it at a time.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use syn::ext::IdentExt as _;

use super::Layer;
use super::names::{
    flatc_swift_case, flatc_swift_field, flatc_swift_type, swift_field, swift_type,
};
use crate::crossing::{Field, Shape};
use crate::mapping::{Mapped, Seq, UNIT};
use crate::refusal::{Language, Refusal, Subject};
use crate::walk::{
    ModelCalls, Sent, fields_of, next_var, seen_through_as, struct_layout, table_slots,
};
use crate::{EVENT_MESSAGE, OPEN_MESSAGE, OPEN_VIEWS, QUERY_MESSAGE, Schema, ShellFnTables};

/// The enum of the arguments a shell pulls the views with.
const VIEW_ARGS: &str = "ViewArgs";

/// The enum of what a shell opens the app with.
const SHELL_OPEN: &str = "ShellOpen";

/// The struct of the shell functions, and the type of the call it is made
/// over.
const SHELL_FNS: &str = "ShellFns";
const SHELL_CALL: &str = "ShellCall";

/// The file-private helpers the sending side writes with.
const HELPERS: &str = r#"
/// The vector of the structs `items`, flatc's, `size` bytes each aligned to
/// `align`: the block aligned so its first struct and the length before it
/// are, then each struct from the last, as FlatBuffers lays out a vector.
fileprivate func _structs<T: FlatBuffers.NativeStruct>(
  _ b: inout FlatBuffers.FlatBufferBuilder, _ items: [T], _ size: Swift.Int, _ align: Swift.Int
) -> FlatBuffers.Offset {
  let whole = Swift.max(align, 4)
  let end = Swift.Int(b.size) &+ items.count &* size
  for _ in 0..<((whole &- end % whole) % whole) {
    b.push(element: Swift.UInt8(0))
  }
  for item in items.reversed() {
    b.create(struct: item)
  }
  return FlatBuffers.Offset(offset: b.push(element: FlatBuffers.UOffset(items.count)))
}

/// An `EventMessage` (a `QueryMessage`) around the call's table `call`:
/// the model's table holding it as the member `callTag` of the model's
/// union, the message holding that as the member `modelTag`.
fileprivate func _message(
  _ b: inout FlatBuffers.FlatBufferBuilder, _ call: FlatBuffers.Offset,
  _ callTag: Swift.UInt8, _ modelTag: Swift.UInt8
) -> [Swift.UInt8] {
  let modelStart = b.startTable(with: 2)
  b.add(element: callTag, at: 4)
  b.add(offset: call, at: 6)
  let model = FlatBuffers.Offset(offset: b.endTable(at: modelStart))
  let messageStart = b.startTable(with: 2)
  b.add(element: modelTag, at: 4)
  b.add(offset: model, at: 6)
  let message = FlatBuffers.Offset(offset: b.endTable(at: messageStart))
  b.finish(offset: message)
  return b.sizedByteArray
}
"#;

/// The sending side of the layer: what the shell's messages reach.
pub(super) struct Writer<'w, 's> {
    schema: &'s Schema,
    layer: &'w mut Layer<'s>,
    /// Every type the sending side declares, for the clash check.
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
        let mut enums = BTreeSet::new();
        for structure in &sent.structs {
            out.push_str(&self.structure(structure, &mut enums));
        }
        for enumeration in &enums {
            out.push_str(&self.enumeration(enumeration));
        }
        for union in &sent.unions {
            out.push_str(&self.union(union));
        }
        for table in &sent.tables {
            if !sent.member_of.contains_key(table) {
                out.push_str(&self.table(table));
            }
        }
        for helper in &sent.helpers {
            if self.layer.tuples.contains(helper.as_str()) {
                out.push_str(&self.table(helper));
            } else {
                out.push_str(&self.helper(helper));
            }
        }
        for (model, word) in sent
            .commands
            .iter()
            .map(|model| (model, "Event"))
            .chain(sent.queries.iter().map(|model| (model, "Queries")))
        {
            out.push_str(&self.calls(model, word));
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
        self.check_names();
        out
    }

    /// A union a shell sends: its enum's `_pack` writes the member's table
    /// and hands its tag with it.
    fn union(&mut self, name: &str) -> String {
        let Some(crossing) = self.schema.get(name) else {
            return String::new();
        };
        let Shape::Union(members) = &crossing.shape else {
            return String::new();
        };
        let mut out = format!(
            "\nextension {} {{\n  \
             /// The member's tag and its table.\n  \
             fileprivate func _pack(_ __b: inout FlatBuffers.FlatBufferBuilder) \
             -> (tag: Swift.UInt8, offset: FlatBuffers.Offset) {{\n    \
             switch self {{\n",
            swift_type(name)
        );
        for (index, member) in members.iter().enumerate() {
            let case = super::swift_case(&member.variant.to_string());
            let fields = fields_of(self.schema, &member.table, &mut self.layer.problems);
            let values: Vec<String> = fields
                .iter()
                .map(|field| swift_field(&field.name))
                .collect();
            if values.is_empty() {
                let _ = writeln!(out, "    case .{case}:");
            } else {
                let _ = writeln!(out, "    case let .{case}({}):", values.join(", "));
            }
            let (body, end) = self.body(fields, &values, &member.table);
            out.push_str(&indent(&body, 6));
            let _ = writeln!(out, "      return (tag: {}, offset: {end})", index + 1);
        }
        out.push_str("    }\n  }\n}\n");
        out
    }

    /// A struct a shell sends: flatc's struct of its value, which the
    /// builder writes inline; the enums it holds noted in `enums`.
    fn structure(&mut self, name: &str, enums: &mut BTreeSet<String>) -> String {
        let Some(layout) = struct_layout(self.schema, name) else {
            return String::new();
        };
        let mut arguments = Vec::new();
        for field in &layout.fields {
            let place = format!("self.{}", swift_field(&field.name));
            self.inline_arguments(
                &field.mapped,
                &place,
                &field.fbs_name(),
                &format!("{name}.{}", field.name),
                &mut arguments,
                enums,
            );
        }
        let flat = flatc_swift_type(name);
        let body = [format!("return {flat}({})", arguments.join(", "))];
        format!(
            "\nextension {} {{\n  \
             /// flatc's struct of the value, which the builder writes inline.\n  \
             fileprivate var __flat: {flat} {{\n{}  }}\n}}\n",
            swift_type(name),
            indent(&body, 4)
        )
    }

    /// The arguments of flatc's struct `init` for a struct's value of the
    /// mapping at `place` – the field `part` of the `.fbs`, an array's
    /// elements one each –; an array's length its struct's `init` checked.
    #[allow(
        clippy::too_many_arguments,
        reason = "the mapping, its place and the lists"
    )]
    fn inline_arguments(
        &mut self,
        mapped: &Mapped,
        place: &str,
        part: &str,
        at: &str,
        arguments: &mut Vec<String>,
        enums: &mut BTreeSet<String>,
    ) {
        let label = flatc_swift_field(part);
        match mapped {
            Mapped::Scalar { .. } => arguments.push(format!("{label}: {place}")),
            Mapped::Enum { ident, .. } => {
                enums.insert(ident.to_string());
                arguments.push(format!("{label}: {place}.__flat"));
            }
            Mapped::Struct { .. } => arguments.push(format!("{label}: {place}.__flat")),
            Mapped::Newtype { inner, .. } => self.inline_arguments(
                inner,
                &format!("{place}.rawValue"),
                part,
                at,
                arguments,
                enums,
            ),
            Mapped::Bytes(Seq::Array { len: Some(len) }) => {
                for index in 0..*len {
                    arguments.push(format!(
                        "{}: {place}[{index}]",
                        flatc_swift_field(&format!("{part}_{index}"))
                    ));
                }
            }
            Mapped::Seq {
                seq: Seq::Array { len: Some(len) },
                inner,
                entry: None,
            } => {
                for index in 0..*len {
                    self.inline_arguments(
                        inner,
                        &format!("{place}[{index}]"),
                        &format!("{part}_{index}"),
                        at,
                        arguments,
                        enums,
                    );
                }
            }
            _ => {
                self.unsendable(at, "a value of no fixed size in a struct");
            }
        }
    }

    /// An enum a struct holds: flatc's case of each of its cases.
    fn enumeration(&mut self, name: &str) -> String {
        let Some(crossing) = self.schema.get(name) else {
            return String::new();
        };
        let Shape::Enum { variants, .. } = &crossing.shape else {
            return String::new();
        };
        let cases: String = variants
            .iter()
            .map(|variant| {
                format!(
                    "    case .{}: return .{}\n",
                    super::swift_case(variant),
                    flatc_swift_case(variant)
                )
            })
            .collect();
        format!(
            "\nextension {} {{\n  \
             /// flatc's case of the value, which a struct holds.\n  \
             fileprivate var __flat: {} {{\n    \
             switch self {{\n{cases}    }}\n  \
             }}\n}}\n",
            swift_type(name),
            flatc_swift_type(name)
        )
    }

    /// A table a shell sends: its struct's `_pack`.
    fn table(&mut self, name: &str) -> String {
        let fields = fields_of(self.schema, name, &mut self.layer.problems);
        let values: Vec<String> = fields
            .iter()
            .map(|field| format!("self.{}", swift_field(&field.name)))
            .collect();
        let (body, end) = self.body(fields, &values, name);
        format!(
            "\nextension {} {{\n  \
             fileprivate func _pack(_ __b: inout FlatBuffers.FlatBufferBuilder) \
             -> FlatBuffers.Offset {{\n{}    return {end}\n  }}\n}}\n",
            swift_type(name),
            indent(&body, 4)
        )
    }

    /// A helper table's function: its fields as parameters, in their order.
    fn helper(&mut self, name: &str) -> String {
        let fields = fields_of(self.schema, name, &mut self.layer.problems);
        let mut parameters = vec!["_ __b: inout FlatBuffers.FlatBufferBuilder".to_string()];
        for field in fields {
            let tipe = self.layer.typed(&field.mapped);
            parameters.push(format!("_ {}: {tipe}", swift_field(&field.name)));
        }
        let values: Vec<String> = fields
            .iter()
            .map(|field| swift_field(&field.name))
            .collect();
        let (body, end) = self.body(fields, &values, name);
        format!(
            "\nfileprivate func {}({}) -> FlatBuffers.Offset {{\n{}  return {end}\n}}\n",
            helper_function(name),
            parameters.join(", "),
            indent(&body, 2)
        )
    }

    /// A model's calls of one kind: a static function per call, writing
    /// its message.
    fn calls(&mut self, model: &ModelCalls<'_>, word: &str) -> String {
        let name = format!("{}{word}", model.model);
        self.names.insert(name.clone());
        let (what, message) = match word {
            "Event" => ("events", EVENT_MESSAGE),
            _ => ("queries", QUERY_MESSAGE),
        };
        let mut out = format!(
            "\n/// The {what} of `{}` a shell sends, each written as the bytes of its\n\
             /// `{message}`.\npublic enum {} {{",
            model.model,
            swift_type(&name)
        );
        let mut functions = Vec::new();
        for call in &model.calls {
            let function = swift_field(&call.function);
            functions.push((function.clone(), Subject::of(call.table)));
            let parameters = self.parameters(call.fields);
            let values: Vec<String> = call
                .fields
                .iter()
                .map(|field| swift_field(&field.name))
                .collect();
            let (body, end) = self.body(call.fields, &values, &call.table.name);
            let _ = write!(
                out,
                "\n  /// `{}::{}`.\n  \
                 public static func {function}({parameters}) -> [Swift.UInt8] {{\n    \
                 var __b = FlatBuffers.FlatBufferBuilder()\n{}    \
                 return _message(&__b, {end}, {}, {})\n  }}\n",
                model.model,
                call.function,
                indent(&body, 4),
                call.call_tag,
                call.model_tag
            );
        }
        self.layer.check_names(functions);
        out.push_str("}\n");
        out
    }

    /// The arguments of the views a shell pulls with arguments: a static
    /// function per view, writing its `ViewArgs_<View>`.
    fn view_args(&mut self, views: &[(&syn::Ident, &'s [Field])]) -> String {
        self.names.insert(VIEW_ARGS.to_string());
        let mut out = format!(
            "\n/// The arguments a shell pulls a view with, each written as the bytes\n\
             /// of its `ViewArgs_<View>`.\npublic enum {VIEW_ARGS} {{"
        );
        let mut functions = Vec::new();
        for (view, fields) in views {
            let function = swift_field(&view.to_string());
            functions.push((function.clone(), Subject::View(view.unraw().to_string())));
            let parameters = self.parameters(fields);
            let values: Vec<String> = fields
                .iter()
                .map(|field| swift_field(&field.name))
                .collect();
            let (body, end) = self.body(fields, &values, &crate::view_args_table(view));
            let _ = write!(
                out,
                "\n  /// The arguments the view `{view}` is pulled with.\n  \
                 public static func {function}({parameters}) -> [Swift.UInt8] {{\n    \
                 var __b = FlatBuffers.FlatBufferBuilder()\n{}    \
                 __b.finish(offset: {end})\n    \
                 return __b.sizedByteArray\n  }}\n",
                indent(&body, 4)
            );
        }
        self.layer.check_names(functions);
        out.push_str("}\n");
        out
    }

    /// What a shell opens the app with: a static `message` writing the
    /// `OpenMessage`, a static `views` writing the `OpenViews`.
    fn open(&mut self, open: Option<&[Field]>, views: Option<&[Field]>) -> String {
        self.names.insert(SHELL_OPEN.to_string());
        let mut out = format!(
            "\n/// What a shell opens the app with, written as bytes: its `{OPEN_MESSAGE}`\n\
             /// and the `{OPEN_VIEWS}` it names.\npublic enum {SHELL_OPEN} {{"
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
                "The `OpenViews` the open names: the views pulled right after the app's\n  \
                 /// state is loaded, each as a pull names it – its kind and the bytes of its\n  \
                 /// arguments –, handed back with the open's answer.",
            ),
        ];
        for (fields, function, table, what) in functions {
            let Some(fields) = fields else {
                continue;
            };
            let parameters = self.parameters(fields);
            let values: Vec<String> = fields
                .iter()
                .map(|field| swift_field(&field.name))
                .collect();
            let (body, end) = self.body(fields, &values, table);
            out.push_str(&format!(
                "\n  /// {what}\n  \
                 public static func {function}({parameters}) -> [Swift.UInt8] {{\n    \
                 var __b = FlatBuffers.FlatBufferBuilder()\n{}    \
                 __b.finish(offset: {end})\n    \
                 return __b.sizedByteArray\n  }}\n",
                indent(&body, 4)
            ));
        }
        out.push_str("}\n");
        out
    }

    /// The shell functions: a struct over the call, a function per shell
    /// function – it writes the function's arguments, calls with its kind
    /// and reads its result.
    fn shell_fns(&mut self, shell_fns: &[(&'s ShellFnTables, &'s [Field])]) -> String {
        self.names.insert(SHELL_FNS.to_string());
        self.names.insert(SHELL_CALL.to_string());
        let mut out = format!(
            "\n/// A shell function's call: the function's kind and the bytes of its\n\
             /// arguments in, the bytes of its result out – the transport's synchronous\n\
             /// call.\n\
             public typealias {SHELL_CALL} = @Sendable (Swift.UInt16, [Swift.UInt8]) throws -> [Swift.UInt8]\n\
             \n/// The app's shell functions – pure functions of the core a shell calls\n\
             /// synchronously –, each written as the bytes of its arguments, called by\n\
             /// its kind and read from the bytes of its result.\n\
             public struct {SHELL_FNS}: Swift.Sendable {{\n  \
             private let __call: {SHELL_CALL}\n\n  \
             /// The shell functions over `call`.\n  \
             public init(call: @escaping {SHELL_CALL}) {{\n    \
             self.__call = call\n  }}\n"
        );
        let mut functions = Vec::new();
        for (shell_fn, fields) in shell_fns {
            let function = swift_field(&shell_fn.function.to_string());
            functions.push((function.clone(), Subject::shell_fn(&shell_fn.function)));
            let parameters = self.parameters(fields);
            let returns = match &shell_fn.returns {
                Some(mapped) => format!(" -> {}", self.layer.typed(mapped)),
                None => String::new(),
            };
            let args = if fields.is_empty() {
                "    let __args: [Swift.UInt8] = []\n".to_string()
            } else {
                let values: Vec<String> = fields
                    .iter()
                    .map(|field| swift_field(&field.name))
                    .collect();
                let table = shell_fn.args.clone().unwrap_or_default();
                let (body, end) = self.body(fields, &values, &table);
                format!(
                    "    var __b = FlatBuffers.FlatBufferBuilder()\n{}    \
                     __b.finish(offset: {end})\n    \
                     let __args = __b.sizedByteArray\n",
                    indent(&body, 4)
                )
            };
            let call = format!("__call({}, __args)", shell_fn.kind);
            let end = match &shell_fn.returns {
                Some(_) => format!("return try {}({call}).value", swift_type(&shell_fn.result)),
                None => format!("_ = try {call}"),
            };
            let _ = write!(
                out,
                "\n  /// The shell function `{}`.\n  \
                 public func {function}({parameters}) throws{returns} {{\n{args}    {end}\n  }}\n",
                shell_fn.function
            );
        }
        self.layer.check_names(functions);
        out.push_str("}\n");
        out
    }

    /// The labelled parameters of the fields: `nil` by default for an
    /// `Option`.
    fn parameters(&mut self, fields: &[Field]) -> String {
        fields
            .iter()
            .map(|field| {
                let tipe = self.layer.typed(&field.mapped);
                let name = swift_field(&field.name);
                if field.mapped.is_optional() {
                    format!("{name}: {tipe} = nil")
                } else {
                    format!("{name}: {tipe}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The statements writing a table of `fields`, each from its value in
    /// `values`: what it refers to first, then the table – a field at its
    /// voffset –, and the name its offset is bound to.
    fn body(&mut self, fields: &[Field], values: &[String], owner: &str) -> (Vec<String>, String) {
        let mut vars = 0;
        let mut before = Vec::new();
        let mut adds = Vec::new();
        for (field, value) in fields.iter().zip(values) {
            let at = format!("{owner}.{}", field.name);
            self.field(field, value, &at, &mut vars, &mut before, &mut adds);
        }
        let start = next_var("__s", &mut vars);
        before.push(format!(
            "let {start} = __b.startTable(with: {})",
            table_slots(fields)
        ));
        before.extend(adds);
        let end = next_var("__r", &mut vars);
        before.push(format!(
            "let {end} = FlatBuffers.Offset(offset: __b.endTable(at: {start}))"
        ));
        (before, end)
    }

    /// The statements writing one field: what it refers to into `before`,
    /// its voffset's into `adds`.
    fn field(
        &mut self,
        field: &Field,
        value: &str,
        at: &str,
        vars: &mut usize,
        before: &mut Vec<String>,
        adds: &mut Vec<String>,
    ) {
        let voffset = field.voffset();
        let (mapped, value) = seen_through_as(&field.mapped, value.to_string(), "rawValue");
        match mapped {
            Mapped::Scalar { .. } => {
                adds.push(format!("__b.add(element: {value}, at: {voffset})"));
            }
            Mapped::Enum { .. } => {
                adds.push(format!("__b.add(element: {value}.rawValue, at: {voffset})"));
            }
            Mapped::Struct { .. } => {
                adds.push(format!(
                    "__b.create(struct: {value}.__flat, position: {voffset})"
                ));
            }
            Mapped::Union { .. } | Mapped::Worded { .. } => {
                let union = next_var("__u", vars);
                before.push(format!("let {union} = {value}._pack(&__b)"));
                adds.push(format!(
                    "__b.add(element: {union}.tag, at: {})",
                    field.type_voffset()
                ));
                adds.push(format!("__b.add(offset: {union}.offset, at: {voffset})"));
            }
            Mapped::Option { inner, wrapper } => {
                let var = next_var("__v", vars);
                let (inner, inner_value) = seen_through_as(inner, var.clone(), "rawValue");
                match (wrapper, inner) {
                    (Some(wrapper), _) => {
                        let offset = next_var("__o", vars);
                        before.push(format!("var {offset} = FlatBuffers.Offset()"));
                        before.push(block(
                            &format!("if let {var} = {value} {{"),
                            &[format!(
                                "{offset} = {}(&__b, {var})",
                                helper_function(wrapper)
                            )],
                        ));
                        adds.push(format!("__b.add(offset: {offset}, at: {voffset})"));
                    }
                    (None, Mapped::Struct { .. }) => {
                        adds.push(block(
                            &format!("if let {var} = {value} {{"),
                            &[format!(
                                "__b.create(struct: {inner_value}.__flat, position: {voffset})"
                            )],
                        ));
                    }
                    (None, Mapped::Union { .. } | Mapped::Worded { .. }) => {
                        let union = next_var("__u", vars);
                        before.push(format!(
                            "var {union}: (tag: Swift.UInt8, offset: FlatBuffers.Offset)? = nil"
                        ));
                        before.push(block(
                            &format!("if let {var} = {value} {{"),
                            &[format!("{union} = {inner_value}._pack(&__b)")],
                        ));
                        adds.push(format!(
                            "__b.add(element: {union}?.tag, at: {})",
                            field.type_voffset()
                        ));
                        adds.push(format!(
                            "__b.add(offset: {union}?.offset ?? FlatBuffers.Offset(), at: {voffset})"
                        ));
                    }
                    (None, inner) => {
                        let offset = next_var("__o", vars);
                        let mut inside = Vec::new();
                        let written = self.offset(inner, &inner_value, at, vars, &mut inside);
                        inside.push(format!("{offset} = {written}"));
                        before.push(format!("var {offset} = FlatBuffers.Offset()"));
                        before.push(block(&format!("if let {var} = {value} {{"), &inside));
                        adds.push(format!("__b.add(offset: {offset}, at: {voffset})"));
                    }
                }
            }
            Mapped::Absent => {
                self.unsendable(at, "a type without values");
            }
            _ => {
                let offset = next_var("__o", vars);
                let written = self.offset(mapped, &value, at, vars, before);
                before.push(format!("let {offset} = {written}"));
                adds.push(format!("__b.add(offset: {offset}, at: {voffset})"));
            }
        }
    }

    /// The expression writing what a reference of the mapping refers to –
    /// a string, bytes, a table, a vector – and handing its offset; what it
    /// writes first goes into `before`.
    fn offset(
        &mut self,
        mapped: &Mapped,
        value: &str,
        at: &str,
        vars: &mut usize,
        before: &mut Vec<String>,
    ) -> String {
        let (mapped, value) = seen_through_as(mapped, value.to_string(), "rawValue");
        match mapped {
            Mapped::Text(_) => format!("__b.create(string: {value})"),
            Mapped::Bytes(_) | Mapped::Uuid => format!("__b.createVector({value})"),
            Mapped::Table { .. } | Mapped::Tuple { .. } | Mapped::Unit => {
                format!("{value}._pack(&__b)")
            }
            Mapped::Seq { seq, inner, entry } => {
                let elements = match seq {
                    Seq::HashSet | Seq::BTreeSet => {
                        let list = next_var("__l", vars);
                        before.push(format!("let {list} = Swift.Array({value})"));
                        list
                    }
                    _ => value.clone(),
                };
                if let Some(entry) = entry {
                    let function = helper_function(entry);
                    return self.offsets(
                        &elements,
                        |item| format!("{function}(&__b, {item})"),
                        vars,
                        before,
                    );
                }
                let (element, item) = seen_through_as(inner, "$0".to_string(), "rawValue");
                let mapped_elements = |projection: &str| {
                    if projection == "$0" {
                        elements.clone()
                    } else {
                        format!("{elements}.map({{ {projection} }})")
                    }
                };
                match element {
                    Mapped::Scalar { .. } => {
                        format!("__b.createVector({})", mapped_elements(&item))
                    }
                    Mapped::Enum { .. } => format!(
                        "__b.createVector({})",
                        mapped_elements(&format!("{item}.rawValue"))
                    ),
                    Mapped::Text(_) => {
                        format!("__b.createVector(ofStrings: {})", mapped_elements(&item))
                    }
                    Mapped::Table { .. } | Mapped::Tuple { .. } | Mapped::Unit => {
                        let (_, packed) = seen_through_as(inner, String::new(), "rawValue");
                        self.offsets(
                            &elements,
                            |item| format!("{item}{packed}._pack(&__b)"),
                            vars,
                            before,
                        )
                    }
                    Mapped::Struct { ident } => {
                        let name = ident.to_string();
                        let Some(layout) = struct_layout(self.schema, &name) else {
                            return self.unsendable(at, "a struct the schema lacks");
                        };
                        let list = next_var("__l", vars);
                        before.push(format!(
                            "let {list} = {}",
                            mapped_elements(&format!("{item}.__flat"))
                        ));
                        format!("_structs(&__b, {list}, {}, {})", layout.size, layout.align)
                    }
                    _ => self.unsendable(at, "an element no vector holds"),
                }
            }
            Mapped::Map { entry, .. } => {
                let list = next_var("__l", vars);
                let key = next_var("__x", vars);
                let of = next_var("__x", vars);
                before.push(format!("var {list}: [FlatBuffers.Offset] = []"));
                before.push(block(
                    &format!("for ({key}, {of}) in {value} {{"),
                    &[format!(
                        "{list}.append({}(&__b, {key}, {of}))",
                        helper_function(entry)
                    )],
                ));
                format!("__b.createVector(ofOffsets: {list})")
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

    /// The vector of the tables `write` writes of each of `elements`, each
    /// offset into a list first.
    fn offsets(
        &mut self,
        elements: &str,
        write: impl Fn(&str) -> String,
        vars: &mut usize,
        before: &mut Vec<String>,
    ) -> String {
        let list = next_var("__l", vars);
        let item = next_var("__x", vars);
        before.push(format!("var {list}: [FlatBuffers.Offset] = []"));
        before.push(block(
            &format!("for {item} in {elements} {{"),
            &[format!("{list}.append({})", write(&item))],
        ));
        format!("__b.createVector(ofOffsets: {list})")
    }

    /// A value the layer cannot write where it found it: a problem, the
    /// mapping and the layer disagreeing.
    fn unsendable(&mut self, at: &str, what: &str) -> String {
        self.layer.problems.push(format!(
            "`{at}`: the Swift typed layer cannot send {what} here"
        ));
        "Swift.fatalError()".to_string()
    }

    /// The sending side's types take no name of a type the layer reads.
    fn check_names(&mut self) {
        let read: BTreeSet<String> = self
            .schema
            .types
            .iter()
            .map(|crossing| crossing.name.clone())
            .chain(self.layer.newtypes.keys().cloned())
            .chain([UNIT.to_string()])
            .collect();
        for name in self.names.intersection(&read) {
            let subject = Subject::of_type(self.schema, |tipe| tipe == name);
            self.layer.refused.push(Refusal::taken(
                subject.unwrap_or_else(|| Subject::newtype(name)),
                Language::Swift,
                format!("the Swift typed layer declares `{name}` for what a shell sends"),
            ));
        }
    }
}

/// The function writing the helper table `name`.
fn helper_function(name: &str) -> String {
    format!("_pack{name}")
}

/// A statement opening a block – `head`, ending in `{` –, its `body`, the
/// closing `}`: one statement of several lines.
fn block(head: &str, body: &[String]) -> String {
    format!("{head}\n{}}}", indent(body, 2))
}

/// The statements, each line indented by `by`, each statement ending its
/// line.
fn indent(statements: &[String], by: usize) -> String {
    let pad = " ".repeat(by);
    statements
        .iter()
        .flat_map(|statement| statement.lines())
        .map(|line| format!("{pad}{line}\n"))
        .collect()
}
