//! What a shell sends, written by the Dart typed layer: its commands and
//! queries as the bytes of an `EventMessage` / `QueryMessage`, and the
//! arguments it pulls a view with as a `ViewArgs_<View>`, each from typed
//! Dart values, through `flat_buffers`' `Builder`.
//!
//! | schema | Dart a shell sends |
//! |---|---|
//! | a model's commands (queries) | `abstract final class <Model>Event` (`<Model>Queries`), a static function per command returning the message's bytes, its parameters named |
//! | a view's arguments | `abstract final class ViewArgs`, a static function per view with parameters |
//! | the open message, the views named at the open | `abstract final class ShellOpen`, a static `message` writing the `OpenMessage` and a static `views` writing the `OpenViews` |
//! | the shell functions | `final class ShellFns` over a `ShellCall`, a method per function – it writes the arguments, calls with the function's kind and reads the result |
//! | table | `final class <Table>T`, its fields named in the constructor – FlatBuffers' name for the object a shell builds |
//! | struct | `final class <Struct>T` the same way, written inline by `_put<Struct>` – aligned, its fields from the last, each padded to its offset, as flatc lays it out; an array's length checked |
//! | union | `sealed class <Union>T`, its members' classes implementing it |
//! | newtype | its extension type – `<Newtype>T` where it holds a table or a union |
//! | enum, scalar, string, bytes, `Option`, list, set, map, tuple, `()` | as the layer reads them |
//!
//! A value is written at its field's slot, as the Rust reader reads it: a
//! reference the Rust writer always writes is always written, an `Option`
//! absent for `null`. A set's elements and a map's entries are written in
//! the order the collection hands them, unsorted: the core reads them into
//! a set or a map of its own, and nothing compares or digests the bytes a
//! shell sends – the core sorts what it writes, for the digest of a view's
//! bytes. So equal content may write other bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use syn::ext::IdentExt as _;

use super::names::{self, dart_field, dart_member};
use super::{Layer, OBJECT_MEMBERS, doc, next_var};
use crate::crossing::{Field, Shape, StructField};
use crate::mapping::{Mapped, Scalar, Seq, UNIT};
use crate::refusal::{Against, Language, Refusal, Subject};
use crate::walk::{ModelCalls, Sent, fields_of, seen_through, slots, struct_layout};
use crate::{EVENT_MESSAGE, OPEN_MESSAGE, OPEN_VIEWS, QUERY_MESSAGE, Schema, ShellFnTables};

/// The class of the arguments a shell pulls the views with.
const VIEW_ARGS: &str = "ViewArgs";

/// The class of what a shell opens the app with.
const SHELL_OPEN: &str = "ShellOpen";

/// The class of the shell functions, and the type of the call it is made
/// over.
const SHELL_FNS: &str = "ShellFns";
const SHELL_CALL: &str = "ShellCall";

/// The name of the class a shell builds a value of the table or the union
/// `name` with: FlatBuffers' object-API name, `<name>T`.
fn dart_sent(name: &str) -> String {
    names::escape_keyword(format!("{name}T"))
}

/// The library-private helpers the sending side writes with.
const HELPERS: &str = r#"
/// A vector of the structs [items], each [size] bytes aligned to [align]:
/// the block aligned so its first struct and the length before it are,
/// then each struct from the last, as FlatBuffers lays out a vector.
$core.int _structs<A>($fb.Builder b, $core.List<A> items, $core.int size,
    $core.int align, void Function(A item) put) {
  final whole = align < 4 ? 4 : align;
  b.pad((-(b.offset + items.length * size)) & (whole - 1));
  for (var i = items.length - 1; i >= 0; i--) {
    put(items[i]);
  }
  return b.endStructVector(items.length);
}

/// [values], an array of [length] values a struct holds inline.
void _fixed($core.List<$core.Object?> values, $core.int length, $core.String at) {
  if (values.length != length) {
    throw $core.ArgumentError.value(values, at, 'holds $length values');
  }
}

/// An `EventMessage` (a `QueryMessage`) around the call's table [call]:
/// the model's table holding it as the member [callTag] of the model's
/// union, the message holding that as the member [modelTag].
$typed.Uint8List _message(
    $fb.Builder b, $core.int call, $core.int callTag, $core.int modelTag) {
  b.startTable(2);
  b.addUint8(0, callTag);
  b.addOffset(1, call);
  final model = b.endTable();
  b.startTable(2);
  b.addUint8(0, modelTag);
  b.addOffset(1, model);
  b.finish(b.endTable());
  return b.buffer;
}
"#;

/// The sending side of the layer: what the shell's messages reach.
pub(super) struct Writer<'w, 's> {
    schema: &'s Schema,
    layer: &'w mut Layer<'s>,
    /// The union each member table implements.
    member_of: BTreeMap<String, String>,
    /// The newtypes holding a table or a union: their representation as a
    /// shell sends it.
    newtypes: BTreeMap<String, String>,
    /// Every class name of the sending side, for the clash check.
    names: BTreeSet<String>,
}

impl<'w, 's> Writer<'w, 's> {
    pub(super) fn new(schema: &'s Schema, layer: &'w mut Layer<'s>) -> Self {
        Self {
            schema,
            layer,
            member_of: BTreeMap::new(),
            newtypes: BTreeMap::new(),
            names: BTreeSet::new(),
        }
    }

    /// The sending side: nothing when the schema has no call and no view
    /// with arguments.
    pub(super) fn emit(mut self) -> String {
        let Sent {
            commands,
            queries,
            view_args,
            open,
            open_views,
            shell_fns,
            tables,
            structs,
            unions,
            member_of,
            helpers,
        } = Sent::of(self.schema, &mut self.layer.problems);
        if commands.is_empty()
            && queries.is_empty()
            && view_args.is_empty()
            && open.is_none()
            && open_views.is_none()
            && shell_fns.is_empty()
        {
            return String::new();
        }
        self.member_of = member_of;

        let mut out = format!("\n// What a shell sends.\n{HELPERS}");
        for structure in &structs {
            out.push_str(&self.structure(structure));
        }
        for union in &unions {
            out.push_str(&self.union(union));
        }
        for table in &tables {
            out.push_str(&self.table(table));
        }
        for helper in &helpers {
            out.push_str(&self.helper(helper));
        }
        for (model, word) in commands
            .iter()
            .map(|model| (model, "Event"))
            .chain(queries.iter().map(|model| (model, "Queries")))
        {
            out.push_str(&self.call_class(model, word));
        }
        if !view_args.is_empty() {
            out.push_str(&self.view_args_class(&view_args));
        }
        if open.is_some() || open_views.is_some() {
            out.push_str(&self.open_class(open, open_views));
        }
        if !shell_fns.is_empty() {
            out.push_str(&self.shell_fns_class(&shell_fns));
        }
        for (name, representation) in self.newtypes.clone() {
            let _ = write!(
                out,
                "\n/// The Rust newtype `{name}`, as a shell sends it.\n\
                 extension type {}({representation} value) {{}}\n",
                dart_sent(&name)
            );
        }
        self.check_names();
        out
    }

    /// The Dart type a shell sends a value of the mapping as: the type the
    /// layer reads it as, but a table's and a union's `<Name>T`.
    fn sent_type(&mut self, mapped: &Mapped) -> String {
        match mapped {
            Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
            | Mapped::Worded { phrase: ident, .. } => dart_sent(&ident.to_string()),
            Mapped::Newtype { ident, inner } => {
                let sent = self.sent_type(inner);
                let read = self.layer.typed(inner);
                let name = ident.to_string();
                if sent == read {
                    return names::escape_keyword(name);
                }
                match self.newtypes.get(&name) {
                    Some(known) if known != &sent => self.layer.problems.push(format!(
                        "the newtype `{name}` holds both `{known}` and `{sent}`"
                    )),
                    Some(_) => {}
                    None => {
                        self.newtypes.insert(name.clone(), sent);
                    }
                }
                dart_sent(&name)
            }
            Mapped::Option { inner, .. } => format!("{}?", self.sent_type(inner)),
            Mapped::Seq { seq, inner, .. } => {
                let element = self.sent_type(inner);
                match seq {
                    Seq::HashSet | Seq::BTreeSet => format!("$core.Set<{element}>"),
                    _ => format!("$core.List<{element}>"),
                }
            }
            Mapped::Map { key, value, .. } => format!(
                "$core.Map<{}, {}>",
                self.sent_type(key),
                self.sent_type(value)
            ),
            Mapped::Tuple { items, .. } => {
                let items: Vec<String> = items.iter().map(|item| self.sent_type(item)).collect();
                match items.as_slice() {
                    [one] => format!("({one},)"),
                    _ => format!("({})", items.join(", ")),
                }
            }
            Mapped::Indirect { inner, .. } => self.sent_type(inner),
            Mapped::Scalar { .. }
            | Mapped::Enum { .. }
            | Mapped::Text(_)
            | Mapped::Bytes(_)
            | Mapped::Uuid
            | Mapped::Unit
            | Mapped::Absent => self.layer.typed(mapped),
        }
    }

    /// A union a shell sends: a sealed class whose static `_pack` writes
    /// the member's table and hands its tag with it.
    fn union(&mut self, name: &str) -> String {
        let Some(crossing) = self.schema.get(name) else {
            return String::new();
        };
        let Shape::Union(members) = &crossing.shape else {
            return String::new();
        };
        let sent = dart_sent(name);
        self.names.insert(sent.clone());
        let mut out = format!(
            "\n{}/// The value a shell sends.\nsealed class {sent} {{\n  \
             /// The member's tag and its table.\n  \
             static ($core.int, $core.int) _pack($fb.Builder $b, {sent} value) => switch (value) {{\n",
            doc(&crossing.origin)
        );
        for (index, member) in members.iter().enumerate() {
            let _ = writeln!(
                out,
                "        final {} v => ({}, v._pack($b)),",
                dart_sent(&member.table),
                index + 1
            );
        }
        out.push_str("      };\n}\n");
        out
    }

    /// A table a shell sends: a class of its fields, packed by `_pack`.
    fn table(&mut self, name: &str) -> String {
        let Some(crossing) = self.schema.get(name) else {
            return String::new();
        };
        let Shape::Table(fields) = &crossing.shape else {
            return String::new();
        };
        let sent = dart_sent(name);
        self.names.insert(sent.clone());
        let implements = self
            .member_of
            .get(name)
            .map(|union| format!(" implements {}", dart_sent(union)))
            .unwrap_or_default();
        let parameters = self.parameters(fields, "this.");
        let mut out = format!(
            "\n{}/// The value a shell sends.\nfinal class {sent}{implements} {{\n  \
             const {sent}({parameters});\n",
            doc(&crossing.origin)
        );
        for field in fields {
            let tipe = self.sent_type(&field.mapped);
            let _ = writeln!(out, "\n  final {tipe} {};", dart_member(&field.name));
        }
        let values: Vec<String> = fields
            .iter()
            .map(|field| dart_member(&field.name))
            .collect();
        let body = self.body(fields, &values, name);
        let _ = write!(
            out,
            "\n  $core.int _pack($fb.Builder $b) {{\n{}    return $b.endTable();\n  }}\n}}\n",
            indent(&body, 4)
        );
        out
    }

    /// A struct a shell sends: a class of its fields, and the function
    /// `_put<Struct>` writing it inline.
    fn structure(&mut self, name: &str) -> String {
        let Some(crossing) = self.schema.get(name) else {
            return String::new();
        };
        let Some(layout) = struct_layout(self.schema, name) else {
            return String::new();
        };
        let sent = dart_sent(name);
        self.names.insert(sent.clone());
        let parameters: Vec<String> = layout
            .fields
            .iter()
            .map(|field| format!("required this.{}", dart_member(&field.name)))
            .collect();
        let mut out = format!(
            "\n{}/// The value a shell sends.\nfinal class {sent} {{\n  \
             const {sent}({{{}}});\n",
            doc(&crossing.origin),
            parameters.join(", ")
        );
        for field in &layout.fields {
            let tipe = self.sent_type(&field.mapped);
            let _ = writeln!(out, "\n  final {tipe} {};", dart_member(&field.name));
        }
        out.push_str("}\n");
        let mut checks = Vec::new();
        let mut parts = Vec::new();
        for field in &layout.fields {
            let place = format!("$v.{}", dart_member(&field.name));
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
        if layout.align > 1 {
            statements.push(format!(
                "$b.pad((-($b.offset + {})) & {});",
                layout.size,
                layout.align - 1
            ));
        }
        let mut end = layout.size;
        for (offset, size, put) in parts.iter().rev() {
            let gap = end.saturating_sub(offset + size);
            if gap > 0 {
                statements.push(format!("$b.pad({gap});"));
            }
            statements.push(put.clone());
            end = *offset;
        }
        let _ = write!(
            out,
            "\nvoid {}($fb.Builder $b, {sent} $v) {{\n{}}}\n",
            put_function(name),
            indent(&statements, 2)
        );
        out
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
        match mapped {
            Mapped::Scalar { scalar, .. } => parts.push((
                offset,
                scalar.size(),
                format!("$b.put{}({place});", scalar_method(*scalar)),
            )),
            Mapped::Enum { repr, .. } => parts.push((
                offset,
                repr.size(),
                format!("$b.put{}({place}.value);", scalar_method(*repr)),
            )),
            Mapped::Struct { ident } => parts.push((
                offset,
                field.element_size,
                format!("{}($b, {place});", put_function(&ident.to_string())),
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
                checks.push(format!("_fixed({place}, {len}, '{at}');"));
                for index in 0..*len {
                    parts.push((offset + index, 1, format!("$b.putUint8({place}[{index}]);")));
                }
            }
            Mapped::Seq {
                seq: Seq::Array { len: Some(len) },
                inner,
                entry: None,
            } => {
                checks.push(format!("_fixed({place}, {len}, '{at}');"));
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

    /// A helper table's function: its fields as parameters, in their order.
    fn helper(&mut self, name: &str) -> String {
        let fields = fields_of(self.schema, name, &mut self.layer.problems);
        let mut parameters = vec!["$fb.Builder $b".to_string()];
        for field in fields {
            let tipe = self.sent_type(&field.mapped);
            parameters.push(format!("{tipe} {}", dart_member(&field.name)));
        }
        let values: Vec<String> = fields
            .iter()
            .map(|field| dart_member(&field.name))
            .collect();
        let body = self.body(fields, &values, name);
        format!(
            "\n$core.int {}({}) {{\n{}  return $b.endTable();\n}}\n",
            helper_function(name),
            parameters.join(", "),
            indent(&body, 2)
        )
    }

    /// A model's calls of one kind: a static function per call, writing
    /// its message.
    fn call_class(&mut self, model: &ModelCalls<'_>, word: &str) -> String {
        let class = names::escape_keyword(format!("{}{word}", model.model));
        self.names.insert(class.clone());
        let what = match word {
            "Event" => "events of",
            _ => "queries of",
        };
        let message = match word {
            "Event" => EVENT_MESSAGE,
            _ => QUERY_MESSAGE,
        };
        let mut out = format!(
            "\n/// The {what} `{}` a shell sends, each written as the bytes of its\n\
             /// `{message}`.\nabstract final class {class} {{",
            model.model
        );
        let mut functions = Vec::new();
        for call in &model.calls {
            let function = dart_field(&call.function);
            functions.push((function.clone(), Subject::of(call.table)));
            let parameters = self.parameters(call.fields, "");
            let values: Vec<String> = call
                .fields
                .iter()
                .map(|field| dart_member(&field.name))
                .collect();
            let body = self.body(call.fields, &values, &call.table.name);
            let _ = write!(
                out,
                "\n  /// `{}::{}`.\n  static $typed.Uint8List {function}({parameters}) {{\n    \
                 final $b = $fb.Builder();\n{}    \
                 return _message($b, $b.endTable(), {}, {});\n  }}\n",
                model.model,
                call.function,
                indent(&body, 4),
                call.call_tag,
                call.model_tag
            );
        }
        self.check_functions(functions);
        out.push_str("}\n");
        out
    }

    /// The arguments of the views a shell pulls with arguments: a static
    /// function per view, writing its `ViewArgs_<View>`.
    fn view_args_class(&mut self, views: &[(&syn::Ident, &'s [Field])]) -> String {
        self.names.insert(VIEW_ARGS.to_string());
        let mut out = format!(
            "\n/// The arguments a shell pulls a view with, each written as the bytes\n\
             /// of its `ViewArgs_<View>`.\nabstract final class {VIEW_ARGS} {{"
        );
        let mut functions = Vec::new();
        for (view, fields) in views {
            let function = dart_field(&view.to_string());
            functions.push((function.clone(), Subject::View(view.unraw().to_string())));
            let parameters = self.parameters(fields, "");
            let values: Vec<String> = fields
                .iter()
                .map(|field| dart_member(&field.name))
                .collect();
            let body = self.body(fields, &values, &crate::view_args_table(view));
            let _ = write!(
                out,
                "\n  /// The arguments the view `{view}` is pulled with.\n  \
                 static $typed.Uint8List {function}({parameters}) {{\n    \
                 final $b = $fb.Builder();\n{}    \
                 $b.finish($b.endTable());\n    \
                 return $b.buffer;\n  }}\n",
                indent(&body, 4)
            );
        }
        self.check_functions(functions);
        out.push_str("}\n");
        out
    }

    /// What a shell opens the app with: a static `message` writing the
    /// `OpenMessage`, a static `views` writing the `OpenViews`.
    fn open_class(&mut self, open: Option<&'s [Field]>, views: Option<&'s [Field]>) -> String {
        self.names.insert(SHELL_OPEN.to_string());
        let mut out = format!(
            "\n/// What a shell opens the app with, written as bytes: its `{OPEN_MESSAGE}`\n\
             /// and the `{OPEN_VIEWS}` it names.\nabstract final class {SHELL_OPEN} {{"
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
            let parameters = self.parameters(fields, "");
            let values: Vec<String> = fields
                .iter()
                .map(|field| dart_member(&field.name))
                .collect();
            let body = self.body(fields, &values, table);
            let _ = write!(
                out,
                "\n  /// {what}\n  \
                 static $typed.Uint8List {function}({parameters}) {{\n    \
                 final $b = $fb.Builder();\n{}    \
                 $b.finish($b.endTable());\n    \
                 return $b.buffer;\n  }}\n",
                indent(&body, 4)
            );
        }
        out.push_str("}\n");
        out
    }

    /// The shell functions: a class over the call, a method per function –
    /// it writes the function's arguments, calls with its kind and reads
    /// its result.
    fn shell_fns_class(&mut self, shell_fns: &[(&'s ShellFnTables, &'s [Field])]) -> String {
        self.names.insert(SHELL_FNS.to_string());
        self.names.insert(SHELL_CALL.to_string());
        let mut out = format!(
            "\n/// A shell function's call: the function's kind and the bytes of its\n\
             /// arguments in, the bytes of its result out – the transport's synchronous\n\
             /// call. A value is read from the result's bytes where they are, as late\n\
             /// as it is used: they stay unchanged while it is.\n\
             typedef {SHELL_CALL} = $typed.Uint8List Function($core.int kind, $typed.Uint8List args);\n\
             \n/// The app's shell functions – pure functions of the core a shell calls\n\
             /// synchronously –, each written as the bytes of its arguments, called by\n\
             /// its kind and read from the bytes of its result.\n\
             final class {SHELL_FNS} {{\n  \
             /// The shell functions over [call].\n  \
             const {SHELL_FNS}({SHELL_CALL} call) : _call = call;\n\n  \
             final {SHELL_CALL} _call;\n"
        );
        let mut functions = Vec::new();
        for (shell_fn, fields) in shell_fns {
            let function = dart_field(&shell_fn.function.to_string());
            functions.push((function.clone(), Subject::shell_fn(&shell_fn.function)));
            let parameters = self.parameters(fields, "");
            let returns = match &shell_fn.returns {
                Some(mapped) => self.layer.typed(mapped),
                None => "void".to_string(),
            };
            let args = if fields.is_empty() {
                "    final $args = $typed.Uint8List(0);\n".to_string()
            } else {
                let values: Vec<String> = fields
                    .iter()
                    .map(|field| dart_member(&field.name))
                    .collect();
                let table = shell_fn.args.clone().unwrap_or_default();
                let body = self.body(fields, &values, &table);
                format!(
                    "    final $b = $fb.Builder();\n{}    \
                     $b.finish($b.endTable());\n    \
                     final $args = $b.buffer;\n",
                    indent(&body, 4)
                )
            };
            let call = format!("_call({}, $args)", shell_fn.kind);
            let end = match &shell_fn.returns {
                Some(_) => format!(
                    "return {}({call}).value;",
                    names::escape_keyword(shell_fn.result.clone())
                ),
                None => format!("{call};"),
            };
            let _ = write!(
                out,
                "\n  /// The shell function `{}`.\n  \
                 {returns} {function}({parameters}) {{\n{args}    {end}\n  }}\n",
                shell_fn.function
            );
        }
        self.check_functions(functions);
        out.push_str("}\n");
        out
    }

    /// The named parameters of the fields: `required` but for an `Option`;
    /// a constructor's as `this.` fields.
    fn parameters(&mut self, fields: &[Field], this: &str) -> String {
        if fields.is_empty() {
            return String::new();
        }
        let parameters: Vec<String> = fields
            .iter()
            .map(|field| {
                let name = dart_member(&field.name);
                if this.is_empty() {
                    let tipe = self.sent_type(&field.mapped);
                    if field.mapped.is_optional() {
                        format!("{tipe} {name}")
                    } else {
                        format!("required {tipe} {name}")
                    }
                } else if field.mapped.is_optional() {
                    format!("{this}{name}")
                } else {
                    format!("required {this}{name}")
                }
            })
            .collect();
        format!("{{{}}}", parameters.join(", "))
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
        let slots = fields
            .iter()
            .map(|field| field.slot + slots(&field.flat))
            .max()
            .unwrap_or(0);
        before.push(format!("$b.startTable({slots});"));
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
            Mapped::Scalar { scalar, .. } => {
                adds.push(format!(
                    "$b.add{}({slot}, {value});",
                    scalar_method(*scalar)
                ));
            }
            Mapped::Enum { repr, .. } => adds.push(format!(
                "$b.add{}({slot}, {value}.value);",
                scalar_method(*repr)
            )),
            Mapped::Struct { ident } => {
                adds.push(format!(
                    "{}($b, {value});",
                    put_function(&ident.to_string())
                ));
                adds.push(format!("$b.addStruct({slot}, $b.offset);"));
            }
            Mapped::Union { ident } | Mapped::Worded { phrase: ident, .. } => {
                let union = next_var("$u", vars);
                before.push(format!(
                    "final {union} = {}._pack($b, {value});",
                    dart_sent(&ident.to_string())
                ));
                adds.push(format!("$b.addUint8({slot}, {union}.$1);"));
                adds.push(format!("$b.addOffset({}, {union}.$2);", slot + 1));
            }
            Mapped::Option { inner, wrapper } => {
                let var = next_var("$v", vars);
                let (inner, inner_value) = seen_through(inner, var.clone());
                match (wrapper, inner) {
                    (Some(wrapper), _) => {
                        let offset = next_var("$o", vars);
                        before.push(format!(
                            "final {offset} = _opt({value}, ({var}) => {}($b, {var}));",
                            helper_function(wrapper)
                        ));
                        adds.push(format!("$b.addOffset({slot}, {offset});"));
                    }
                    (None, Mapped::Struct { ident }) => {
                        adds.push(format!(
                            "if ({value} case final {var}?) {{ {}($b, {inner_value}); \
                             $b.addStruct({slot}, $b.offset); }}",
                            put_function(&ident.to_string())
                        ));
                    }
                    (None, Mapped::Union { ident } | Mapped::Worded { phrase: ident, .. }) => {
                        let union = next_var("$u", vars);
                        before.push(format!(
                            "final {union} = _opt({value}, ({var}) => {}._pack($b, {inner_value}));",
                            dart_sent(&ident.to_string())
                        ));
                        adds.push(format!("$b.addUint8({slot}, {union}?.$1);"));
                        adds.push(format!("$b.addOffset({}, {union}?.$2);", slot + 1));
                    }
                    (None, inner) => {
                        let offset = next_var("$o", vars);
                        let written = self.offset(inner, &inner_value, at, vars);
                        before.push(format!(
                            "final {offset} = _opt({value}, ({var}) => {written});"
                        ));
                        adds.push(format!("$b.addOffset({slot}, {offset});"));
                    }
                }
            }
            Mapped::Absent => {
                self.unsendable(at, "a type without values");
            }
            _ => {
                let offset = next_var("$o", vars);
                let written = self.offset(mapped, &value, at, vars);
                before.push(format!("final {offset} = {written};"));
                adds.push(format!("$b.addOffset({slot}, {offset});"));
            }
        }
    }

    /// The expression writing what a reference of the mapping refers to –
    /// a string, bytes, a table, a vector – and handing its offset.
    fn offset(&mut self, mapped: &Mapped, value: &str, at: &str, vars: &mut usize) -> String {
        let (mapped, value) = seen_through(mapped, value.to_string());
        match mapped {
            Mapped::Text(_) => format!("$b.writeString({value})"),
            Mapped::Bytes(_) | Mapped::Uuid => format!("$b.writeListUint8({value})"),
            Mapped::Table { .. } => format!("{value}._pack($b)"),
            Mapped::Unit => format!("{}($b)", helper_function(UNIT)),
            Mapped::Tuple { name, items } => {
                let parts: Vec<String> = (1..=items.len())
                    .map(|index| format!("{value}.${index}"))
                    .collect();
                format!("{}($b, {})", helper_function(name), parts.join(", "))
            }
            Mapped::Seq { seq, inner, entry } => {
                let elements = match seq {
                    Seq::HashSet | Seq::BTreeSet => format!("{value}.toList()"),
                    _ => value.clone(),
                };
                let element = next_var("$e", vars);
                if let Some(entry) = entry {
                    return format!(
                        "$b.writeList([for (final {element} in {elements}) {}($b, {element})])",
                        helper_function(entry)
                    );
                }
                let (inner, item) = seen_through(inner, element.clone());
                match inner {
                    Mapped::Scalar { scalar, .. } if item == element => {
                        format!("$b.writeList{}({elements})", scalar_method(*scalar))
                    }
                    Mapped::Scalar { scalar, .. } => format!(
                        "$b.writeList{}([for (final {element} in {elements}) {item}])",
                        scalar_method(*scalar)
                    ),
                    Mapped::Enum { repr, .. } => format!(
                        "$b.writeList{}([for (final {element} in {elements}) {item}.value])",
                        scalar_method(*repr)
                    ),
                    Mapped::Text(_) => format!(
                        "$b.writeList([for (final {element} in {elements}) $b.writeString({item})])"
                    ),
                    Mapped::Table { .. } => format!(
                        "$b.writeList([for (final {element} in {elements}) {item}._pack($b)])"
                    ),
                    Mapped::Struct { ident } => {
                        let name = ident.to_string();
                        let Some(layout) = struct_layout(self.schema, &name) else {
                            return self.unsendable(at, "a struct the schema lacks");
                        };
                        format!(
                            "_structs($b, {elements}, {}, {}, ({element}) => {}($b, {item}))",
                            layout.size,
                            layout.align,
                            put_function(&name)
                        )
                    }
                    _ => self.unsendable(at, "an element no vector holds"),
                }
            }
            Mapped::Map { entry, .. } => {
                let entries = next_var("$e", vars);
                format!(
                    "$b.writeList([for (final {entries} in {value}.entries) \
                     {}($b, {entries}.key, {entries}.value)])",
                    helper_function(entry)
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
            "`{at}`: the Dart typed layer cannot send {what} here"
        ));
        "(throw $core.UnsupportedError(''))".to_string()
    }

    /// A class's functions: no two alike, no member of `Object`, none
    /// private to the layer's library.
    fn check_functions(&mut self, functions: Vec<(String, Subject)>) {
        for (function, subject) in &functions {
            if OBJECT_MEMBERS.contains(&function.as_str()) {
                self.layer.refused.push(Refusal::reserved(
                    subject.clone(),
                    Language::Dart,
                    format!("every Dart object has a member `{function}`"),
                ));
            }
            if function.starts_with('_') {
                self.layer.refused.push(Refusal::new(
                    subject.clone(),
                    Against::Unspellable,
                    Language::Dart,
                    format!("Dart takes `{function}` for one private to its library"),
                ));
            }
        }
        self.layer.check_unique(functions.into_iter());
    }

    /// The sending side's class names take no name of the reading side.
    fn check_names(&mut self) {
        let read: BTreeSet<String> = self
            .schema
            .types
            .iter()
            .map(|crossing| names::escape_keyword(crossing.name.clone()))
            .chain(self.layer.newtypes.keys().cloned())
            .collect();
        let sent: BTreeSet<String> = self
            .names
            .iter()
            .cloned()
            .chain(self.newtypes.keys().map(|name| dart_sent(name)))
            .collect();
        for name in sent.intersection(&read) {
            let subject = Subject::of_type(self.schema, |tipe| {
                names::escape_keyword(tipe.to_string()) == *name
            });
            self.layer.refused.push(Refusal::taken(
                subject.unwrap_or_else(|| Subject::Newtype(name.clone())),
                Language::Dart,
                format!("the Dart typed layer sends a value as `{name}`"),
            ));
        }
    }
}

/// The function writing the helper table `name`.
fn helper_function(name: &str) -> String {
    format!("_pack{name}")
}

/// The function writing the struct `name` inline.
fn put_function(name: &str) -> String {
    format!("_put{name}")
}

/// The `Builder`'s name for a scalar: `addUint32`, `writeListUint32`.
fn scalar_method(scalar: Scalar) -> &'static str {
    match scalar {
        Scalar::Bool => "Bool",
        Scalar::U8 => "Uint8",
        Scalar::I8 => "Int8",
        Scalar::U16 => "Uint16",
        Scalar::I16 => "Int16",
        Scalar::U32 => "Uint32",
        Scalar::I32 => "Int32",
        Scalar::U64 => "Uint64",
        Scalar::I64 => "Int64",
        Scalar::F32 => "Float32",
        Scalar::F64 => "Float64",
    }
}

/// The statements, each on a line of its own, indented by `by`.
fn indent(statements: &[String], by: usize) -> String {
    let pad = " ".repeat(by);
    statements
        .iter()
        .map(|statement| format!("{pad}{statement}\n"))
        .collect()
}
