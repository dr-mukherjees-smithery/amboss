//! The Dart typed layer over `flatc --dart`'s readers: what a shell reads
//! as Dart types, each field read once and kept – and what it sends,
//! written from Dart values (`dart/write.rs`).
//!
//! flatc's readers hand a reference as nullable, a union as `dynamic`, an
//! `Option` of a scalar as its wrapper table, a map as a list of entries,
//! and throw on an enum value or a union member they do not know. Over them
//! the layer writes, per schema type:
//!
//! | schema | Dart |
//! |---|---|
//! | table | a `final class` of the same name, a `late final` field per field (the app's name as flatc names a getter, [`dart_member`]); a constructor from the buffer's bytes |
//! | struct | a `final class` of the same name, its fields read when it is (an array's from flatc's getters of its elements, `<name>0`, `<name>1`, …) |
//! | union | a `sealed class`, its members' classes implementing it; a member this build does not know throws a `FormatException` when read |
//! | enum | an `enum` with its `value`, the variants lowerCamel; a value this build does not know throws a `FormatException` when read |
//! | newtype | an extension type of its name over its inner type |
//! | `Option<T>` | `T?` (an `int?` from a scalar's wrapper table) |
//! | `[T]`, a set, a map | `List<T>`, `Set<T>`, `Map<K, V>`, unmodifiable |
//! | tuple, `()` | a record |
//! | `[ubyte]`, `string` | `List<int>`, `String` |
//!
//! The helper tables (an `Option`'s wrapper, an entry, a tuple, `Unit`)
//! are folded into the values that hold them – no class of their own, but
//! for a view's root. A reference the Rust writer always writes and the
//! buffer lacks is a malformed buffer: reading it throws a
//! `FormatException`.
//!
//! A shell sends its commands, its queries and a view's arguments through
//! the layer too: a function per call writes its message's bytes from
//! typed values, a table's value a class `<Table>T`, a union's a sealed
//! class `<Union>T` (`dart/write.rs`).
//!
//! The library imports `dart:core` under a prefix, so an app's type may be
//! named `Error` or `Duration`: `$core`, `dart:typed_data` as `$typed`,
//! `flat_buffers` as `$fb` and flatc's readers as `$flat`. A prefix begins
//! with `$`, which no Rust name holds, so a field or a type may be named
//! `core`, `typed` or `flat` (an app's `CurlFrame.flat`) without hiding
//! one – nor `fb`, which flatc's readers import `flat_buffers` as: the
//! `.fbs` names such a field `amboss_fb`, so flatc's getter hides nothing.
//! The layer's names are flatc 25.9.23's ([`dart_type`], [`dart_field`]) –
//! a field's of its name in the `.fbs` where it calls flatc's getter, of
//! the app's name where it names the field itself ([`dart_member`]: `$`
//! before a keyword, a member of `Object`, a private name). The output is
//! the same bytes for the same schema.

mod names;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub(crate) use names::escape_keyword;
pub use names::{dart_field, dart_member, dart_type};

use crate::crossing::{CrossingType, Field, Origin, Shape, StructField, StructLayout};
use crate::emit::{NAMESPACE, emit_fbs};
pub use crate::files::WriteError;
use crate::files::write;
use crate::mapping::{Mapped, Scalar, Seq};
use crate::refusal::{Language, Refusal, Subject, alike, written};
use crate::walk::{Reading, next_var, origin_doc};
use crate::{Schema, SchemaError};

/// The file `flatc --dart` writes the readers of `<stem>.fbs` into.
pub fn flatc_dart_file(stem: &str) -> String {
    format!("{stem}_{NAMESPACE}_generated.dart")
}

/// Members of `Object`: flatc's getter of a field so named would override
/// one, and a field of the layer would too – the `.fbs` renames such a
/// field, the layer names it with a `$` ([`dart_member`]).
pub(crate) const OBJECT_MEMBERS: &[&str] = &["hashCode", "runtimeType", "toString", "noSuchMethod"];

/// The prefix flatc's Dart readers import `flat_buffers` under (the
/// layer's own prefixes begin with `$`): a getter of the name would hide it
/// in flatc's code, so the `.fbs` renames such a field.
const FLATC_PREFIX: &str = "fb";

/// Whether flatc 25.9.23's Dart readers do not compile with a field named
/// `name` – a union's where `union` –, so the `.fbs` renames it: a union
/// whose getter is a keyword escaped (`$on`: its member's type is read
/// from `$onType`, which flatc declares as `onType`), a getter `fb` (it
/// hides flatc's prefix of `flat_buffers`), a member of `Object` (its
/// getter would override it) or a private one (`_hidden` is `_Hidden`,
/// which the layer cannot call from its library).
pub(crate) fn flatc_breaks_on(name: &str, union: bool) -> bool {
    let getter = dart_field(name);
    (union && getter.starts_with('$'))
        || getter == FLATC_PREFIX
        || OBJECT_MEMBERS.contains(&getter.as_str())
        || getter.starts_with('_')
}

/// Members of a typed enum a variant may not be named: an `enum`'s own
/// (`index`, `values`), `Object`'s, and the layer's `value`.
const ENUM_MEMBERS: &[&str] = &[
    "value",
    "values",
    "index",
    "hashCode",
    "runtimeType",
    "toString",
    "noSuchMethod",
];

/// The Dart typed layer of the schema, over flatc's readers imported from
/// `readers` (the file [`flatc_dart_file`] names, beside the layer).
///
/// # Errors
/// A name the layer cannot give Dart: two fields or two variants of one
/// name in Dart.
pub fn emit_dart(schema: &Schema, readers: &str) -> Result<String, SchemaError> {
    let (layer, out) = emitted(schema, readers);
    written(out, layer.problems, layer.refused)
}

/// The names the layer cannot give Dart.
pub(crate) fn refused(schema: &Schema) -> Vec<Refusal> {
    emitted(schema, "").0.refused
}

fn emitted<'s>(schema: &'s Schema, readers: &str) -> (Layer<'s>, String) {
    let mut layer = Layer::new(schema);
    let mut out = String::new();
    let _ = write!(
        out,
        "// Generated by Amboss from the app's Rust types: do not edit.\n\
         //\n\
         // The typed layer over flatc's readers ({readers}).\n\
         // ignore_for_file: type=lint, unused_element, unused_field, unused_import\n\
         \n\
         import 'dart:core' as $core;\n\
         import 'dart:typed_data' as $typed;\n\
         \n\
         import 'package:flat_buffers/flat_buffers.dart' as $fb;\n\
         \n\
         import '{}' as $flat;\n\
         {HELPERS}",
        dart_string_content(readers)
    );
    let mut sorted: Vec<&CrossingType> = schema.types.iter().collect();
    sorted.sort_by(|a, b| (group(a), &a.name).cmp(&(group(b), &b.name)));
    for crossing in sorted {
        match &crossing.shape {
            Shape::Enum { variants, .. } => out.push_str(&layer.enumeration(crossing, variants)),
            Shape::Union(_) => out.push_str(&layer.union(crossing)),
            Shape::Table(fields) if layer.has_class(&crossing.name) => {
                out.push_str(&layer.table(crossing, fields));
            }
            Shape::Table(_) => {}
            Shape::Struct(layout) => out.push_str(&layer.structure(crossing, layout)),
        }
    }
    let sent = write::Writer::new(schema, &mut layer).emit();
    for (name, representation) in &layer.newtypes {
        let _ = write!(
            out,
            "\n/// The Rust newtype `{name}`.\nextension type {}({representation} value) {{}}\n",
            names::escape_keyword(name.clone())
        );
    }
    out.push_str(&sent);
    (layer, out)
}

/// The helpers the layer's fields read with: private to the library.
const HELPERS: &str = r#"
/// [value], which the Rust writer always writes: a buffer without it is
/// malformed.
T _present<T>(T? value, $core.String at) =>
    value ?? (throw $core.FormatException('$at is missing'));

/// [read] of [value], `null` for none.
B? _opt<A, B>(A? value, B Function(A value) read) =>
    value == null ? null : read(value);

/// The elements of [list], each read by its index: flatc's lazy list reads
/// an element when asked, so [read] catches what that throws.
$core.List<B> _list<A, B>(
        $core.List<A> list, B Function($core.List<A> list, $core.int i) read) =>
    $core.List<B>.unmodifiable(
        $core.Iterable<B>.generate(list.length, (i) => read(list, i)));

$core.Set<B> _set<A, B>(
        $core.List<A> list, B Function($core.List<A> list, $core.int i) read) =>
    $core.Set<B>.unmodifiable(
        $core.Iterable<B>.generate(list.length, (i) => read(list, i)));

$core.Map<K, V> _map<A, K, V>(
        $core.List<A> entries, K Function(A entry) key, V Function(A entry) value) =>
    $core.Map<K, V>.unmodifiable($core.Map<K, V>.fromEntries(
        entries.map((entry) => $core.MapEntry(key(entry), value(entry)))));

/// A member of the union [union] this build's readers do not know – bytes
/// of a newer build: reading it fails, as the Rust reader refuses it.
$core.FormatException _unknownMember($core.String union) =>
    $core.FormatException('$union holds a member this build does not know');

/// A value of the enum [enumeration] this build's readers do not know –
/// bytes of a newer build: reading it fails, as the Rust reader refuses it.
$core.FormatException _unknownValue($core.String enumeration) =>
    $core.FormatException('$enumeration holds a value this build does not know');
"#;

/// The order the `.fbs` declares in: enums, structs, unions, tables.
fn group(crossing: &CrossingType) -> u8 {
    match crossing.shape {
        Shape::Enum { .. } => 0,
        Shape::Struct(_) => 1,
        Shape::Union(_) => 2,
        Shape::Table(_) => 3,
    }
}

/// Where a field's value is read from: flatc's getter on an object, or a
/// value in hand (a list's element, a wrapper's content).
enum Source<'s> {
    Getter { owner: &'s str, field: &'s str },
    Value(&'s str),
}

struct Layer<'a> {
    schema: &'a Schema,
    /// The helper tables folded into the values holding them.
    folded: BTreeSet<&'a str>,
    /// The unions each table is a member of.
    member_of: BTreeMap<&'a str, Vec<&'a str>>,
    /// Each newtype's representation type.
    newtypes: BTreeMap<String, String>,
    problems: Vec<String>,
    refused: Vec<Refusal>,
}

impl<'a> Layer<'a> {
    fn new(schema: &'a Schema) -> Self {
        let Reading { folded, member_of } = Reading::of(schema);
        Self {
            schema,
            folded,
            member_of,
            newtypes: BTreeMap::new(),
            problems: Vec::new(),
            refused: Vec::new(),
        }
    }

    fn has_class(&self, table: &str) -> bool {
        !self.folded.contains(table)
    }

    fn enumeration(&mut self, crossing: &CrossingType, variants: &[String]) -> String {
        let name = names::escape_keyword(crossing.name.clone());
        let label = dart_string_content(&crossing.name);
        let values: Vec<String> = variants.iter().map(|variant| enum_value(variant)).collect();
        let schema = self.schema;
        self.check_unique(
            values.iter().cloned().zip(
                variants
                    .iter()
                    .map(|variant| Subject::variant(schema, crossing, variant)),
            ),
        );
        let mut out = format!("\n{}enum {name} {{\n", doc(&crossing.origin));
        let last = values.len().saturating_sub(1);
        for (index, value) in values.iter().enumerate() {
            let end = if index == last { ';' } else { ',' };
            let _ = writeln!(out, "  {value}({index}){end}");
        }
        let _ = write!(
            out,
            "\n  const {name}(this.value);\n\n  \
             /// The value the schema gives it.\n  \
             final $core.int value;\n\n  \
             static {name} _of($core.int Function() value) {{\n    \
             try {{\n      \
             return switch (value()) {{\n"
        );
        for (index, value) in values.iter().enumerate() {
            let _ = writeln!(out, "        {index} => {name}.{value},");
        }
        let _ = write!(
            out,
            "        _ => throw _unknownValue('{label}'),\n      \
             }};\n    \
             }} on $core.StateError {{\n      \
             throw _unknownValue('{label}');\n    \
             }}\n  \
             }}\n\
             }}\n"
        );
        out
    }

    fn union(&mut self, crossing: &CrossingType) -> String {
        let Shape::Union(members) = &crossing.shape else {
            return String::new();
        };
        let name = names::escape_keyword(crossing.name.clone());
        let label = dart_string_content(&crossing.name);
        let mut out = format!(
            "\n{}sealed class {name} {{\n  \
             static {name}? _of($core.int? Function() tag, $core.Object? Function() table) {{\n    \
             try {{\n      \
             return switch (tag()) {{\n        \
             null || 0 => null,\n",
            doc(&crossing.origin)
        );
        for (index, member) in members.iter().enumerate() {
            let _ = writeln!(
                out,
                "        {} => {}._(_present(table(), '{}') as $flat.{}),",
                index + 1,
                names::escape_keyword(member.table.clone()),
                label,
                dart_type(&member.table)
            );
        }
        let _ = write!(
            out,
            "        _ => throw _unknownMember('{label}'),\n      \
             }};\n    \
             }} on $core.StateError {{\n      \
             throw _unknownMember('{label}');\n    \
             }}\n  \
             }}\n\
             }}\n"
        );
        out
    }

    fn table(&mut self, crossing: &CrossingType, fields: &[Field]) -> String {
        let name = names::escape_keyword(crossing.name.clone());
        let readers = dart_type(&crossing.name);
        let implements = match self.member_of.get(crossing.name.as_str()) {
            Some(unions) => {
                let unions: Vec<String> = unions
                    .iter()
                    .map(|union| names::escape_keyword((*union).to_string()))
                    .collect();
                format!(" implements {}", unions.join(", "))
            }
            None => String::new(),
        };
        let mut out = format!(
            "\n{}final class {name}{implements} {{\n  \
             {name}._(this._flat);\n\n  \
             /// The `{}` a buffer is rooted in.\n  \
             factory {name}($core.List<$core.int> bytes) => {name}._($flat.{readers}(bytes));\n\n  \
             final $flat.{readers} _flat;\n",
            doc(&crossing.origin),
            crossing.name
        );
        let members: Vec<String> = fields
            .iter()
            .map(|field| dart_member(&field.name))
            .collect();
        self.check_unique(
            members.iter().cloned().zip(
                fields
                    .iter()
                    .map(|field| Subject::field(crossing, &field.name)),
            ),
        );
        for (field, member) in fields.iter().zip(&members) {
            let at = format!("{}.{}", crossing.name, field.name);
            let tipe = self.typed(&field.mapped);
            let mut vars = 0;
            let value = self.read(
                &field.mapped,
                Source::Getter {
                    owner: "_flat",
                    field: &field.fbs_name(),
                },
                &at,
                &mut vars,
            );
            let _ = write!(out, "\n  late final {tipe} {member} = {value};\n");
        }
        out.push_str("}\n");
        out
    }

    /// A struct: a class over flatc's struct reader, each field read when
    /// the struct is – flatc's reader reads the buffer at each call.
    fn structure(&mut self, crossing: &CrossingType, layout: &StructLayout) -> String {
        let name = names::escape_keyword(crossing.name.clone());
        let readers = dart_type(&crossing.name);
        let fields: Vec<String> = layout
            .fields
            .iter()
            .map(|field| dart_member(&field.name))
            .collect();
        let of = |field: &StructField| Subject::field(crossing, &field.name);
        self.check_unique(fields.iter().cloned().zip(layout.fields.iter().map(of)));
        let getters = layout.fields.iter().flat_map(|field| {
            let parts = field.parts().into_iter();
            parts.map(move |(part, _)| (dart_field(&part), of(field)))
        });
        self.refused
            .extend(alike(getters, Language::Dart, |getter| {
                format!("flatc's Dart reader gives both a getter `{getter}`")
            }));
        let mut initializers = Vec::new();
        let mut declared = String::new();
        for (field, member) in layout.fields.iter().zip(&fields) {
            let at = format!("{}.{}", crossing.name, field.name);
            let tipe = self.typed(&field.mapped);
            let value = self.inline(&field.mapped, &field.fbs_name(), &at);
            initializers.push(format!("{member} = {value}"));
            let _ = write!(declared, "\n  final {tipe} {member};\n");
        }
        format!(
            "\n{}final class {name} {{\n  \
             {name}._($flat.{readers} $f)\n      : {};\n{declared}}}\n",
            doc(&crossing.origin),
            initializers.join(",\n        ")
        )
    }

    /// The expression reading a struct's field `name` of the mapping from
    /// flatc's struct `$f`: an array gathered from its elements' getters.
    fn inline(&mut self, mapped: &Mapped, name: &str, at: &str) -> String {
        let getter = |part: &str| format!("$f.{}", dart_field(part));
        match mapped {
            Mapped::Newtype { ident, inner } => format!(
                "{}({})",
                names::escape_keyword(ident.to_string()),
                self.inline(inner, name, at)
            ),
            Mapped::Bytes(Seq::Array { len: Some(len) }) => {
                let items: Vec<String> = (0..*len)
                    .map(|index| getter(&format!("{name}_{index}")))
                    .collect();
                format!("$core.List<$core.int>.unmodifiable([{}])", items.join(", "))
            }
            Mapped::Seq {
                seq: Seq::Array { len: Some(len) },
                inner,
                entry: None,
            } => {
                let element = self.typed(inner);
                let mut vars = 0;
                let items: Vec<String> = (0..*len)
                    .map(|index| {
                        self.convert(inner, &getter(&format!("{name}_{index}")), at, &mut vars)
                    })
                    .collect();
                format!("$core.List<{element}>.unmodifiable([{}])", items.join(", "))
            }
            Mapped::Scalar { .. } | Mapped::Enum { .. } | Mapped::Struct { .. } => {
                let mut vars = 0;
                self.convert(mapped, &getter(name), at, &mut vars)
            }
            _ => self.unreadable(at, "a value of no fixed size in a struct"),
        }
    }

    /// Each of the names Dart has is one thing's.
    fn check_unique(&mut self, named: impl Iterator<Item = (String, Subject)>) {
        self.refused.extend(alike(named, Language::Dart, |name| {
            format!("both are named `{name}`")
        }));
    }

    /// The Dart type a value of the mapping is.
    fn typed(&mut self, mapped: &Mapped) -> String {
        match mapped {
            Mapped::Scalar { scalar, .. } => scalar_type(*scalar).to_string(),
            Mapped::Enum { ident, .. }
            | Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
            | Mapped::Worded { phrase: ident, .. } => names::escape_keyword(ident.to_string()),
            Mapped::Text(_) => "$core.String".to_string(),
            Mapped::Bytes(_) | Mapped::Uuid => "$core.List<$core.int>".to_string(),
            Mapped::Newtype { ident, inner } => {
                let representation = self.typed(inner);
                let name = ident.to_string();
                match self.newtypes.get(&name) {
                    Some(known) if known != &representation => self.problems.push(format!(
                        "the newtype `{name}` holds both `{known}` and `{representation}`"
                    )),
                    Some(_) => {}
                    None => {
                        self.newtypes.insert(name.clone(), representation);
                    }
                }
                names::escape_keyword(name)
            }
            Mapped::Unit => "()".to_string(),
            Mapped::Option { inner, .. } => format!("{}?", self.typed(inner)),
            Mapped::Seq { seq, inner, .. } => {
                let element = self.typed(inner);
                match seq {
                    Seq::HashSet | Seq::BTreeSet => format!("$core.Set<{element}>"),
                    _ => format!("$core.List<{element}>"),
                }
            }
            Mapped::Map { key, value, .. } => {
                format!("$core.Map<{}, {}>", self.typed(key), self.typed(value))
            }
            Mapped::Tuple { items, .. } => {
                let items: Vec<String> = items.iter().map(|item| self.typed(item)).collect();
                format!("({})", items.join(", "))
            }
            Mapped::Indirect { inner, .. } => self.typed(inner),
            Mapped::Absent => "$core.Never".to_string(),
        }
    }

    /// The expression reading a value of the mapping from `source`: of the
    /// type [`Layer::typed`] names, a reference the buffer lacks thrown as
    /// malformed – but under an `Option`, where it is `None`.
    fn read(&mut self, mapped: &Mapped, source: Source, at: &str, vars: &mut usize) -> String {
        self.read_as(mapped, source, at, vars, false)
    }

    fn read_as(
        &mut self,
        mapped: &Mapped,
        source: Source,
        at: &str,
        vars: &mut usize,
        optional: bool,
    ) -> String {
        let (owner, field) = match source {
            Source::Value(value) => return self.convert(mapped, value, at, vars),
            Source::Getter { owner, field } => (owner, field),
        };
        let getter = format!("{owner}.{}", dart_field(field));
        let quoted = dart_string_content(at);
        match mapped {
            Mapped::Scalar { .. } | Mapped::Enum { .. } => self.convert(mapped, &getter, at, vars),
            Mapped::Union { ident } | Mapped::Worded { phrase: ident, .. } => {
                let tag = format!("{owner}.{}", dart_field(&format!("{field}_type")));
                let union = format!(
                    "{}._of(() => {tag}?.value, () => {getter})",
                    names::escape_keyword(ident.to_string())
                );
                if optional {
                    union
                } else {
                    format!("_present({union}, '{quoted}')")
                }
            }
            Mapped::Option {
                inner,
                wrapper: Some(_),
            } => {
                let wrapper = next_var("w", vars);
                let value = self.read(
                    inner,
                    Source::Getter {
                        owner: &wrapper,
                        field: "value",
                    },
                    at,
                    vars,
                );
                format!("_opt({getter}, ({wrapper}) => {value})")
            }
            Mapped::Option {
                inner,
                wrapper: None,
            } => self.read_as(inner, Source::Getter { owner, field }, at, vars, true),
            Mapped::Newtype { ident, inner } => {
                let value =
                    self.read_as(inner, Source::Getter { owner, field }, at, vars, optional);
                let name = names::escape_keyword(ident.to_string());
                if optional {
                    let var = next_var("v", vars);
                    format!("_opt({value}, ({var}) => {name}({var}))")
                } else {
                    format!("{name}({value})")
                }
            }
            Mapped::Indirect { inner, .. } => {
                self.read_as(inner, Source::Getter { owner, field }, at, vars, optional)
            }
            Mapped::Text(_) | Mapped::Bytes(_) | Mapped::Uuid if optional => getter,
            Mapped::Table { ident } | Mapped::Struct { ident } if optional => format!(
                "_opt({getter}, {}._)",
                names::escape_keyword(ident.to_string())
            ),
            Mapped::Tuple { .. } | Mapped::Unit | Mapped::Seq { .. } | Mapped::Map { .. }
                if optional =>
            {
                let var = next_var("v", vars);
                let value = self.convert(mapped, &var, at, vars);
                format!("_opt({getter}, ({var}) => {value})")
            }
            Mapped::Tuple { .. } | Mapped::Unit => {
                let var = next_var("t", vars);
                let value = self.convert(mapped, &var, at, vars);
                format!("_present(_opt({getter}, ({var}) => {value}), '{quoted}')")
            }
            Mapped::Absent => self.unreadable(at, "a type without values"),
            _ => {
                let present = format!("_present({getter}, '{quoted}')");
                self.convert(mapped, &present, at, vars)
            }
        }
    }

    /// The expression converting `value` – flatc's value, in hand – to the
    /// layer's type.
    fn convert(&mut self, mapped: &Mapped, value: &str, at: &str, vars: &mut usize) -> String {
        match mapped {
            Mapped::Scalar { .. } | Mapped::Text(_) | Mapped::Bytes(_) | Mapped::Uuid => {
                value.to_string()
            }
            Mapped::Enum { ident, .. } => format!(
                "{}._of(() => {value}.value)",
                names::escape_keyword(ident.to_string())
            ),
            Mapped::Table { ident } | Mapped::Struct { ident } => {
                format!("{}._({value})", names::escape_keyword(ident.to_string()))
            }
            Mapped::Newtype { ident, inner } => {
                let inner = self.convert(inner, value, at, vars);
                format!("{}({inner})", names::escape_keyword(ident.to_string()))
            }
            Mapped::Indirect { inner, .. } => self.convert(inner, value, at, vars),
            Mapped::Unit => "()".to_string(),
            Mapped::Tuple { items, .. } => {
                let items: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        let field = format!("field{index}");
                        self.read(
                            item,
                            Source::Getter {
                                owner: value,
                                field: &field,
                            },
                            &format!("{at}.{field}"),
                            vars,
                        )
                    })
                    .collect();
                format!("({})", items.join(", "))
            }
            Mapped::Seq { seq, inner, entry } => {
                let list = next_var("l", vars);
                let index = next_var("i", vars);
                let element = format!("{list}[{index}]");
                let at = format!("{at}[]");
                let read = match entry {
                    Some(_) => self.read(
                        inner,
                        Source::Getter {
                            owner: &element,
                            field: "value",
                        },
                        &at,
                        vars,
                    ),
                    None => self.read(inner, Source::Value(&element), &at, vars),
                };
                let helper = match seq {
                    Seq::HashSet | Seq::BTreeSet => "_set",
                    _ => "_list",
                };
                format!("{helper}({value}, ({list}, {index}) => {read})")
            }
            Mapped::Map { key, value: of, .. } => {
                let entry = next_var("e", vars);
                let key = self.read(
                    key,
                    Source::Getter {
                        owner: &entry,
                        field: "key",
                    },
                    &format!("{at}.key"),
                    vars,
                );
                let of = self.read(
                    of,
                    Source::Getter {
                        owner: &entry,
                        field: "value",
                    },
                    &format!("{at}.value"),
                    vars,
                );
                format!("_map({value}, ({entry}) => {key}, ({entry}) => {of})")
            }
            Mapped::Union { .. } | Mapped::Worded { .. } => {
                self.unreadable(at, "a union outside a table's field")
            }
            Mapped::Option { .. } => self.unreadable(at, "an `Option` outside a table's field"),
            Mapped::Absent => self.unreadable(at, "a type without values"),
        }
    }

    /// A value the schema never holds where the layer found it – a problem,
    /// the mapping and the layer disagreeing.
    fn unreadable(&mut self, at: &str, what: &str) -> String {
        self.problems.push(format!(
            "`{at}`: the Dart typed layer cannot read {what} here"
        ));
        "(throw $core.UnsupportedError(''))".to_string()
    }
}

/// A typed enum's value for the variant `variant`: lowerCamel as flatc
/// names a field, `$` before a Dart keyword or a member of the enum.
fn enum_value(variant: &str) -> String {
    let value = dart_field(variant);
    if ENUM_MEMBERS.contains(&value.as_str()) {
        format!("${value}")
    } else {
        value
    }
}

fn scalar_type(scalar: Scalar) -> &'static str {
    match scalar {
        Scalar::Bool => "$core.bool",
        Scalar::F32 | Scalar::F64 => "$core.double",
        Scalar::U8
        | Scalar::I8
        | Scalar::U16
        | Scalar::I16
        | Scalar::U32
        | Scalar::I32
        | Scalar::U64
        | Scalar::I64 => "$core.int",
    }
}

/// The doc line of a class: the Rust it stands for.
fn doc(origin: &Origin) -> String {
    format!("/// {}\n", origin_doc(origin))
}

/// Text inside a single-quoted Dart string: `$`, `'` and `\` escaped.
fn dart_string_content(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('$', "\\$")
}

/// Where the app's codegen step writes: the schema's `.fbs`, which
/// `flatc --dart -o <dart>` compiles into [`flatc_dart_file`], and the
/// typed layer beside it, `<dart>/<stem>.dart`.
#[derive(Debug, Clone, Copy)]
pub struct DartFiles<'p> {
    pub fbs: &'p Path,
    pub dart: &'p Path,
}

/// Writes the schema's `.fbs` and its Dart typed layer, each unless it
/// holds that content already – an unchanged schema leaves the build
/// tools' timestamps alone. Returns the typed layer's path; `flatc --dart`
/// writes its readers beside it.
///
/// # Errors
/// What [`emit_dart`] refuses, a `.fbs` path without a file name, a file
/// that cannot be written.
pub fn write_dart(schema: &Schema, files: &DartFiles) -> Result<PathBuf, WriteError> {
    let stem = files
        .fbs
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| WriteError::NoStem(files.fbs.to_path_buf()))?;
    let layer = emit_dart(schema, &flatc_dart_file(stem)).map_err(WriteError::Schema)?;
    let typed = files.dart.join(format!("{stem}.dart"));
    write(files.fbs, &emit_fbs(&schema.types))?;
    write(&typed, &layer)?;
    Ok(typed)
}
