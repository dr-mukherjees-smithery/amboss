//! The Rust typed layer: what a Rust shell – an app's CLI, its integration
//! tests – reads of the core's bytes, as Rust values of its own, and what
//! it sends, written as bytes (`rust/write.rs`). It reads with Amboss's
//! checked reader – the one the core reads a shell's bytes with,
//! `amboss_core::flat`, which checks every offset, length and string – and
//! writes with FlatBuffers' builder that module re-exports, through the
//! path the shell names the module by (an app's `app_wiring::flat`). So a
//! Rust shell needs no `flatc`, and no tool runs at its build: the layer
//! is a string the shell's `build.rs` writes.
//!
//! | schema | Rust |
//! |---|---|
//! | table | a `struct` of the same name – named, tuple or unit as the app's is –, its fields `pub`, `from_bytes` reading the table a buffer is rooted in |
//! | struct | a `struct` of the same name – named or tuple –, its fields `pub`, read from its bytes inline and written as them (`amboss_flat::InlineStruct`) |
//! | union | an `enum`, a variant per member holding the member's fields (a tuple variant's by position) |
//! | enum | a fieldless `enum` of its scalar's `#[repr]`, `value()` and `of(value)` |
//! | newtype | a tuple struct of its name over its inner type |
//! | `Option<T>` | `Option<T>` (an optional scalar from its wrapper table) |
//! | `Vec<T>`, `&[T]`, `VecDeque<T>`, `Box<[T]>` | `Vec<T>` |
//! | `[T; N]` | `[T; N]` where the app spells `N` as a number, else `Vec<T>` |
//! | a set, a map | `BTreeSet<T>`, `BTreeMap<K, V>` – written in their order, so equal content writes equal bytes |
//! | tuple, `()` | the tuple – a struct of the tuple's table beyond twelve items, for which Rust derives nothing –, `()` |
//! | `string`, `[ubyte]`, `uuid::Uuid` | `String`, `Vec<u8>` (`[u8; N]`), `[u8; 16]` |
//! | `Box<T>`, `Arc<T>`, `Rc<T>` | `Box<T>`: a type holding itself keeps its size |
//! | `&T`, `Cow<T>` | `T` |
//!
//! Every type derives `Debug`, `Clone` and `PartialEq`, and `Eq`, `Hash`,
//! `PartialOrd` and `Ord` where it holds no float; a withheld one
//! (`#[amboss::withheld]`) derives no `Debug`: its own prints its name and
//! "withheld". Reading is eager and
//! owned: a value holds no buffer, and what the bytes hold that this build
//! cannot take – an enum's value or a union's member it does not know, a
//! reference the core always writes and the buffer lacks – is a
//! `FlatError` while it is read, never a default. An `Option`'s wrapper
//! table, an entry table and a tuple's table are folded into the values
//! holding them.
//!
//! A shell includes the file into a module of its own (`include!`): there
//! it names the flat module `amboss_flat`, Rust's prelude types bare – an
//! app's type named as one of them is refused –, and its helpers
//! `present` and `message`. The output is the same bytes for the same
//! schema.

mod names;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub use names::{rust_calls_module, rust_ident, rust_snake};

pub(crate) use names::unraw;

use crate::crossing::{
    CrossingType, Field, FlatType, Shape, StructField, StructLayout, UnionMember,
};
use crate::emit::group;
use crate::files::{WriteError, write};
use crate::mapping::{Indirection, Mapped, Scalar, Seq, Width};
use crate::refusal::{Language, Refusal, Subject, written};
use crate::walk::{Reading, next_var, origin_doc};
use crate::{Schema, SchemaError};

/// The name the layer gives the flat module it reads and writes with.
pub const FLAT: &str = "amboss_flat";

/// The most items of a tuple the layer holds as a Rust tuple: Rust derives
/// `Debug`, `PartialEq`, … for no longer one.
pub const MOST_TUPLE_ITEMS: usize = 12;

/// The prelude's names the layer writes bare: no type of the app may hide
/// one.
const PRELUDE: &[&str] = &[
    "Box", "Err", "None", "Ok", "Option", "Result", "Some", "String", "Vec",
];

/// The derives of a type holding no float, and of one holding a float.
const DERIVE_ORDERED: &str = "#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]";
const DERIVE_FLOAT: &str = "#[derive(Debug, Clone, PartialEq)]";
/// The derives of an enum.
const DERIVE_ENUM: &str = "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]";

/// The Rust typed layer of the schema, reading and writing with the module
/// at the path `flat` (`app_wiring::flat`, `amboss_core::flat`).
///
/// # Errors
/// A name the layer cannot give Rust: a type hiding a prelude type the
/// layer names bare, a field the layer's own names would take (`__…`), a
/// newtype holding two types, a set's element or a map's key holding a
/// float, a type holding itself by value – through no `Box`, `Vec` or map
/// –, two models sending from one module.
pub fn emit_rust(schema: &Schema, flat: &str) -> Result<String, SchemaError> {
    let (layer, out) = emitted(schema, flat);
    written(out, layer.problems, layer.refused)
}

/// The names the layer cannot give Rust.
pub(crate) fn refused(schema: &Schema) -> Vec<Refusal> {
    emitted(schema, "").0.refused
}

fn emitted<'s>(schema: &'s Schema, flat: &str) -> (Layer<'s>, String) {
    let mut layer = Layer::new(schema);
    let mut out = format!(
        "// Generated by Amboss from the app's Rust types: do not edit.\n\
         //\n\
         // The Rust typed layer: what a Rust shell reads of the core's bytes and\n\
         // what it sends, read and written with `{flat}`. A shell includes it\n\
         // into a module of its own; it uses some of it, and the enums are the\n\
         // app's, as large as the app's:\n\
         //\n\
         //     #[allow(\n\
         //         dead_code,\n\
         //         clippy::large_enum_variant,\n\
         //         reason = \"the generated layer: all a shell may read and send, as the app holds it\"\n\
         //     )]\n\
         //     mod amboss {{\n\
         //         include!(concat!(env!(\"OUT_DIR\"), \"/<the layer's file>\"));\n\
         //     }}\n\
         \n\
         use {flat} as {FLAT};\n\
         \n\
         /// `value`, which the core always writes: bytes without it are malformed.\n\
         fn present<T>(value: Option<T>, at: &str) -> Result<T, {FLAT}::FlatError> {{\n    \
         value.ok_or_else(|| {FLAT}::FlatError::missing(at))\n\
         }}\n"
    );
    let mut sorted: Vec<&CrossingType> = schema.types.iter().collect();
    sorted.sort_by(|a, b| (group(a), &a.name).cmp(&(group(b), &b.name)));
    for crossing in sorted {
        match &crossing.shape {
            Shape::Enum { repr, variants } => {
                layer.check_type_name(&crossing.name, Subject::of(crossing));
                out.push_str(&layer.enumeration(crossing, *repr, variants));
            }
            Shape::Union(members) => {
                layer.check_type_name(&crossing.name, Subject::of(crossing));
                out.push_str(&layer.union(crossing, members));
            }
            Shape::Table(fields) => {
                if layer.has_struct(&crossing.name) {
                    layer.check_type_name(&crossing.name, Subject::of(crossing));
                    out.push_str(&layer.table(crossing, fields));
                }
            }
            Shape::Struct(layout) => {
                layer.check_type_name(&crossing.name, Subject::of(crossing));
                out.push_str(&layer.structure(crossing, layout));
            }
        }
    }
    for (name, inner) in layer.newtypes.clone() {
        layer.check_type_name(&name, Subject::newtype(&name));
        if layer.big_tuples.contains(name.as_str()) {
            layer.refused.push(Refusal::taken(
                Subject::newtype(&name),
                Language::Rust,
                format!("the Rust typed layer declares the schema's own `{name}`"),
            ));
        }
        let tipe = layer.typed(&inner);
        let _ = write!(
            out,
            "\n/// The Rust newtype `{name}`.\n{}\npub struct {name}(pub {tipe});\n{}",
            layer.derive(&name),
            layer.withheld_debug(&name)
        );
    }
    let sent = write::Writer::new(schema, &mut layer).emit();
    out.push_str(&sent);
    (layer, out)
}

/// A Rust expression reading a value: its code – `?` in it where reading
/// may fail –, and the function it is a call of, where it is one call of
/// that function on `argument` (a vector's elements are mapped through the
/// function by its path, as clippy asks).
struct Read {
    code: String,
    call: Option<(String, String)>,
}

impl Read {
    fn plain(code: String) -> Self {
        Self { code, call: None }
    }

    /// `function(argument)`, `?` after it where `fails`.
    fn call(function: &str, argument: &str, fails: bool) -> Self {
        let question = if fails { "?" } else { "" };
        Self {
            code: format!("{function}({argument}){question}"),
            call: Some((function.to_string(), argument.to_string())),
        }
    }

    fn fails(&self) -> bool {
        self.code.contains('?')
    }

    /// The function the value is a call of on `argument`, if it is one.
    fn call_on(&self, argument: &str) -> Option<&str> {
        match &self.call {
            Some((function, called)) if called == argument => Some(function),
            _ => None,
        }
    }
}

/// Where a value is read from: a scalar as read, or what a reference field
/// gives – an `Option` of a `&str`, a `&[u8]`, a `FlatTable`, a
/// `FlatUnion`, a `FlatVector` –, or such a reference known present.
enum Raw {
    Scalar(String),
    Reference(String),
    Present(String),
}

struct Layer<'a> {
    schema: &'a Schema,
    /// The helper tables folded into the values holding them, and the
    /// unions each table is a member of: a variant of the union's enum, no
    /// struct.
    reading: Reading<'a>,
    /// The tuples' tables of more than [`MOST_TUPLE_ITEMS`] items: a struct
    /// each.
    big_tuples: BTreeSet<&'a str>,
    /// Each newtype's inner type.
    newtypes: BTreeMap<String, Mapped>,
    /// The types – tables, unions, newtypes, long tuples – holding a float.
    floats: BTreeSet<String>,
    problems: Vec<String>,
    refused: Vec<Refusal>,
}

impl<'a> Layer<'a> {
    fn new(schema: &'a Schema) -> Self {
        let mut layer = Self {
            schema,
            reading: Reading::of(schema),
            big_tuples: BTreeSet::new(),
            newtypes: BTreeMap::new(),
            floats: BTreeSet::new(),
            problems: Vec::new(),
            refused: Vec::new(),
        };
        for crossing in &schema.types {
            match &crossing.shape {
                Shape::Table(fields) => {
                    for field in fields {
                        layer.note(&field.mapped);
                    }
                }
                Shape::Struct(layout) => {
                    for field in &layout.fields {
                        layer.note(&field.mapped);
                    }
                }
                Shape::Enum { .. } | Shape::Union(_) => {}
            }
        }
        layer.find_floats();
        layer.value_cycles();
        layer
    }

    /// Notes the newtypes and the long tuples a value of the mapping holds.
    fn note(&mut self, mapped: &'a Mapped) {
        match mapped {
            Mapped::Newtype { ident, inner } => {
                let name = ident.to_string();
                match self.newtypes.get(&name) {
                    Some(known) if known != &**inner => self.problems.push(format!(
                        "the newtype `{name}` holds two types: one of them is another's"
                    )),
                    Some(_) => {}
                    None => {
                        self.newtypes.insert(name, (**inner).clone());
                    }
                }
                self.note(inner);
            }
            Mapped::Tuple { name, items } => {
                if items.len() > MOST_TUPLE_ITEMS {
                    self.big_tuples.insert(name);
                }
                for item in items {
                    self.note(item);
                }
            }
            Mapped::Option { inner, .. }
            | Mapped::Seq { inner, .. }
            | Mapped::Indirect { inner, .. } => self.note(inner),
            Mapped::Map { key, value, .. } => {
                self.note(key);
                self.note(value);
            }
            Mapped::Scalar { .. }
            | Mapped::Enum { .. }
            | Mapped::Text(_)
            | Mapped::Bytes(_)
            | Mapped::Uuid
            | Mapped::Table { .. }
            | Mapped::Struct { .. }
            | Mapped::Union { .. }
            | Mapped::Worded { .. }
            | Mapped::Unit
            | Mapped::Absent => {}
        }
    }

    /// Whether the table is a struct of its own: neither folded into the
    /// value holding it nor a variant of a union's enum – but a long
    /// tuple's.
    fn has_struct(&self, table: &str) -> bool {
        (!self.reading.folded.contains(table) || self.big_tuples.contains(table))
            && !self.reading.member_of.contains_key(table)
    }

    /// The fields each named type of the layer holds – a struct's, a
    /// union's members', a long tuple's –, and each newtype's inner type.
    fn holders(&self) -> Vec<(String, Vec<&Mapped>)> {
        let mut holders: Vec<(String, Vec<&Mapped>)> = Vec::new();
        for crossing in &self.schema.types {
            match &crossing.shape {
                Shape::Table(fields) if self.has_struct(&crossing.name) => holders.push((
                    crossing.name.clone(),
                    fields.iter().map(|field| &field.mapped).collect(),
                )),
                Shape::Union(members) => holders.push((
                    crossing.name.clone(),
                    members
                        .iter()
                        .flat_map(|member| schema_fields(self.schema, &member.table))
                        .map(|field| &field.mapped)
                        .collect(),
                )),
                Shape::Struct(layout) => holders.push((
                    crossing.name.clone(),
                    layout.fields.iter().map(|field| &field.mapped).collect(),
                )),
                Shape::Table(_) | Shape::Enum { .. } => {}
            }
        }
        for (name, inner) in &self.newtypes {
            holders.push((name.clone(), vec![inner]));
        }
        holders
    }

    /// The types holding a float, through any other type: `Eq`, `Hash` and
    /// `Ord` are not derived for them.
    fn find_floats(&mut self) {
        let mut refers: Vec<(String, bool, BTreeSet<String>)> = Vec::new();
        for (name, held) in self.holders() {
            let mut float = false;
            let mut named = BTreeSet::new();
            for mapped in held {
                self.refers_to(mapped, &mut float, &mut named);
            }
            refers.push((name, float, named));
        }
        loop {
            let before = self.floats.len();
            for (name, float, named) in &refers {
                if *float || named.iter().any(|other| self.floats.contains(other)) {
                    self.floats.insert(name.clone());
                }
            }
            if self.floats.len() == before {
                break;
            }
        }
    }

    /// Whether a value of the mapping holds a float itself, and the named
    /// types it holds.
    fn refers_to(&self, mapped: &Mapped, float: &mut bool, named: &mut BTreeSet<String>) {
        match mapped {
            Mapped::Scalar {
                scalar: Scalar::F32 | Scalar::F64,
                ..
            } => *float = true,
            Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
            | Mapped::Worded { phrase: ident, .. }
            | Mapped::Newtype { ident, .. } => {
                named.insert(ident.to_string());
            }
            Mapped::Tuple { name, items } => {
                if self.big_tuples.contains(name.as_str()) {
                    named.insert(name.clone());
                } else {
                    for item in items {
                        self.refers_to(item, float, named);
                    }
                }
            }
            Mapped::Option { inner, .. }
            | Mapped::Seq { inner, .. }
            | Mapped::Indirect { inner, .. } => self.refers_to(inner, float, named),
            Mapped::Map { key, value, .. } => {
                self.refers_to(key, float, named);
                self.refers_to(value, float, named);
            }
            Mapped::Scalar { .. }
            | Mapped::Enum { .. }
            | Mapped::Text(_)
            | Mapped::Bytes(_)
            | Mapped::Uuid
            | Mapped::Unit
            | Mapped::Absent => {}
        }
    }

    /// Whether a value of the mapping has an order: it holds no float.
    fn is_ordered(&self, mapped: &Mapped) -> bool {
        let mut float = false;
        let mut named = BTreeSet::new();
        self.refers_to(mapped, &mut float, &mut named);
        !float && named.iter().all(|name| !self.floats.contains(name))
    }

    /// The derives of the named type.
    fn derive(&self, name: &str) -> String {
        self.printed(
            name,
            if self.floats.contains(name) {
                DERIVE_FLOAT
            } else {
                DERIVE_ORDERED
            },
        )
    }

    /// The derives `derive` of the type: without `Debug` where its values
    /// are withheld ([`Layer::withheld_debug`] writes it).
    fn printed(&self, name: &str, derive: &str) -> String {
        if self.schema.withheld.contains(name) {
            derive.replacen("Debug, ", "", 1)
        } else {
            derive.to_string()
        }
    }

    /// The `Debug` of a type whose values are withheld; nothing for any
    /// other.
    fn withheld_debug(&self, name: &str) -> String {
        if !self.schema.withheld.contains(name) {
            return String::new();
        }
        format!(
            "\nimpl ::core::fmt::Debug for {name} {{\n    \
             fn fmt(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {{\n        \
             formatter.write_str(\"{}(withheld)\")\n    \
             }}\n\
             }}\n",
            unraw(name)
        )
    }

    /// A Rust value holds its fields inline – an `Option`'s too –, so a
    /// type holding itself by value, through no `Box`, `Vec` or map, has no
    /// size: refused.
    fn value_cycles(&mut self) {
        let mut holds: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (name, held) in self.holders() {
            let mut inline = BTreeSet::new();
            for mapped in held {
                self.held_by_value(mapped, &mut inline);
            }
            holds.insert(name, inline);
        }
        for name in holds.keys() {
            if reaches(&holds, name) {
                self.problems.push(format!(
                    "`{name}` holds itself by value (through an `Option`, a reference or a \
                     newtype): the Rust typed layer owns its values; hold it in a `Box` or a `Vec`"
                ));
            }
        }
    }

    /// The named types a value of the mapping holds inline.
    fn held_by_value(&self, mapped: &Mapped, held: &mut BTreeSet<String>) {
        match mapped {
            Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
            | Mapped::Worded { phrase: ident, .. }
            | Mapped::Newtype { ident, .. } => {
                held.insert(ident.to_string());
            }
            Mapped::Tuple { name, items } => {
                if self.big_tuples.contains(name.as_str()) {
                    held.insert(name.clone());
                } else {
                    for item in items {
                        self.held_by_value(item, held);
                    }
                }
            }
            Mapped::Indirect {
                via: Indirection::Ref | Indirection::Cow,
                inner,
            }
            | Mapped::Option { inner, .. } => self.held_by_value(inner, held),
            Mapped::Indirect { .. }
            | Mapped::Seq { .. }
            | Mapped::Map { .. }
            | Mapped::Scalar { .. }
            | Mapped::Enum { .. }
            | Mapped::Text(_)
            | Mapped::Bytes(_)
            | Mapped::Uuid
            | Mapped::Unit
            | Mapped::Absent => {}
        }
    }

    fn check_type_name(&mut self, name: &str, subject: Subject) {
        if PRELUDE.contains(&name) {
            self.refused.push(Refusal::taken(
                subject,
                Language::Rust,
                format!("the Rust typed layer names Rust's `{name}`, which the type would hide"),
            ));
        }
    }

    /// The layer's names of a table's fields: none of the layer's own
    /// (`__…`).
    fn check_fields(&mut self, table: &str, fields: &[Field]) {
        for field in fields {
            let subject = Subject::field_of(self.schema, table, &field.name);
            self.check_name(&field.name, subject);
        }
    }

    fn check_name(&mut self, name: &str, subject: Subject) {
        let name = unraw(name);
        if name.starts_with("__") {
            self.refused.push(Refusal::taken(
                subject,
                Language::Rust,
                "the Rust typed layer's own names begin with `__`",
            ));
        }
    }

    fn enumeration(
        &mut self,
        crossing: &CrossingType,
        repr: Scalar,
        variants: &[String],
    ) -> String {
        let name = &crossing.name;
        let scalar = repr.rust();
        let mut declared = String::new();
        let mut arms = String::new();
        for (index, variant) in variants.iter().enumerate() {
            let _ = writeln!(declared, "    {variant} = {index},");
            let _ = writeln!(arms, "            {index} => Ok(Self::{variant}),");
        }
        let widened = if repr == Scalar::U16 {
            "other".to_string()
        } else {
            "u16::from(other)".to_string()
        };
        format!(
            "\n/// {}\n{}\n\
             #[repr({scalar})]\n\
             pub enum {name} {{\n{declared}}}\n\
             \n\
             impl {name} {{\n    \
             /// The value the schema holds for it.\n    \
             pub fn value(self) -> {scalar} {{\n        \
             self as {scalar}\n    \
             }}\n\
             \n    \
             /// The variant of `value`: one this build does not know – bytes of a\n    \
             /// newer build – is refused.\n    \
             pub fn of(value: {scalar}) -> Result<Self, {FLAT}::FlatError> {{\n        \
             match value {{\n{arms}            \
             other => Err({FLAT}::FlatError::unknown_variant(\"{name}\", {widened})),\n        \
             }}\n    \
             }}\n\
             }}\n{}",
            origin_doc(&crossing.origin),
            self.printed(name, DERIVE_ENUM),
            self.withheld_debug(name)
        )
    }

    fn union(&mut self, crossing: &CrossingType, members: &[UnionMember]) -> String {
        let name = &crossing.name;
        let mut declared = String::new();
        let mut arms = String::new();
        for (index, member) in members.iter().enumerate() {
            let variant = member.variant.to_string();
            let fields = self.table_fields(&member.table);
            self.check_fields(&member.table, fields);
            let owner = format!("{name}::{variant}");
            let mut vars = 0;
            let values: Vec<String> = fields
                .iter()
                .map(|field| {
                    self.read_field(
                        field,
                        "__union.table",
                        &format!("{owner}.{}", field.name),
                        &mut vars,
                    )
                    .code
                })
                .collect();
            let types: Vec<String> = fields
                .iter()
                .map(|field| self.typed(&field.mapped))
                .collect();
            let (declaration, built) = if fields.is_empty() {
                (variant.clone(), format!("Self::{variant}"))
            } else if is_positional(fields) {
                (
                    format!("{variant}({})", types.join(", ")),
                    format!("Self::{variant}({})", values.join(", ")),
                )
            } else {
                let names: Vec<String> =
                    fields.iter().map(|field| rust_ident(&field.name)).collect();
                let declared_fields: Vec<String> = names
                    .iter()
                    .zip(&types)
                    .map(|(field, tipe)| format!("{field}: {tipe}"))
                    .collect();
                let built_fields: Vec<String> = names
                    .iter()
                    .zip(&values)
                    .map(|(field, value)| format!("{field}: {value}"))
                    .collect();
                let built_lines: String = built_fields
                    .iter()
                    .map(|field| format!("                {field},\n"))
                    .collect();
                (
                    format!("{variant} {{ {} }}", declared_fields.join(", ")),
                    format!("Self::{variant} {{\n{built_lines}            }}"),
                )
            };
            let _ = writeln!(declared, "    {declaration},");
            let _ = writeln!(arms, "            {} => Ok({built}),", index + 1);
        }
        format!(
            "\n/// {}\n{}\npub enum {name} {{\n{declared}}}\n\
             \n\
             impl {name} {{\n    \
             fn read_flat(__union: {FLAT}::FlatUnion<'_>) -> Result<Self, {FLAT}::FlatError> {{\n        \
             match __union.tag {{\n{arms}            \
             __tag => Err({FLAT}::FlatError::unknown_variant(\"{name}\", u16::from(__tag))),\n        \
             }}\n    \
             }}\n\
             }}\n{}",
            origin_doc(&crossing.origin),
            self.derive(name),
            self.withheld_debug(name)
        )
    }

    fn table(&mut self, crossing: &CrossingType, fields: &[Field]) -> String {
        let name = &crossing.name;
        self.check_fields(name, fields);
        let allow = if name.contains('_') {
            "#[allow(non_camel_case_types, reason = \"the schema's name\")]\n"
        } else {
            ""
        };
        let doc = if self.big_tuples.contains(name.as_str()) {
            "/// A Rust tuple of more than twelve items, by position.".to_string()
        } else {
            format!("/// {}", origin_doc(&crossing.origin))
        };
        let mut vars = 0;
        let values: Vec<String> = fields
            .iter()
            .map(|field| {
                self.read_field(
                    field,
                    "__table",
                    &format!("{name}.{}", field.name),
                    &mut vars,
                )
                .code
            })
            .collect();
        let types: Vec<String> = fields
            .iter()
            .map(|field| self.typed(&field.mapped))
            .collect();
        let positional = is_positional(fields) || self.big_tuples.contains(name.as_str());
        let (declaration, built) = if fields.is_empty() {
            (format!("pub struct {name};"), "Self".to_string())
        } else if positional {
            let declared: Vec<String> = types.iter().map(|tipe| format!("pub {tipe}")).collect();
            (
                format!("pub struct {name}({});", declared.join(", ")),
                format!("Self({})", values.join(", ")),
            )
        } else {
            let mut declared = String::new();
            let mut built = String::new();
            for ((field, tipe), value) in fields.iter().zip(&types).zip(&values) {
                let field = rust_ident(&field.name);
                let _ = writeln!(declared, "    pub {field}: {tipe},");
                let _ = writeln!(built, "            {field}: {value},");
            }
            (
                format!("pub struct {name} {{\n{declared}}}"),
                format!("Self {{\n{built}        }}"),
            )
        };
        format!(
            "\n{doc}\n{}\n{allow}{declaration}\n\
             \n\
             impl {name} {{\n    \
             /// The `{name}` the bytes are rooted in.\n    \
             pub fn from_bytes(bytes: &[u8]) -> Result<Self, {FLAT}::FlatError> {{\n        \
             let buffer = {FLAT}::FlatBuffer::new(bytes);\n        \
             Self::read_flat(buffer.root()?)\n    \
             }}\n\
             \n    \
             fn read_flat(__table: {FLAT}::FlatTable<'_>) -> Result<Self, {FLAT}::FlatError> {{\n        \
             Ok({built})\n    \
             }}\n\
             }}\n{}",
            self.derive(name),
            self.withheld_debug(name)
        )
    }

    /// A struct: its Rust struct – named or tuple as the app's is – read
    /// from its bytes, each field at its offset.
    fn structure(&mut self, crossing: &CrossingType, layout: &StructLayout) -> String {
        let name = &crossing.name;
        for field in &layout.fields {
            self.check_name(&field.name, Subject::field(crossing, &field.name));
        }
        let allow = if name.contains('_') {
            "#[allow(non_camel_case_types, reason = \"the schema's name\")]\n"
        } else {
            ""
        };
        let values: Vec<String> = layout
            .fields
            .iter()
            .map(|field| {
                self.inline_read(
                    &field.mapped,
                    field.offset,
                    field.element_size,
                    &format!("{name}.{}", field.name),
                )
            })
            .collect();
        let types: Vec<String> = layout
            .fields
            .iter()
            .map(|field| self.typed(&field.mapped))
            .collect();
        let positional = is_positional_struct(&layout.fields);
        let (declaration, built) = if positional {
            let declared: Vec<String> = types.iter().map(|tipe| format!("pub {tipe}")).collect();
            (
                format!("pub struct {name}({});", declared.join(", ")),
                format!("Self({})", values.join(", ")),
            )
        } else {
            let mut declared = String::new();
            let mut built = String::new();
            for ((field, tipe), value) in layout.fields.iter().zip(&types).zip(&values) {
                let field = rust_ident(&field.name);
                let _ = writeln!(declared, "    pub {field}: {tipe},");
                let _ = writeln!(built, "            {field}: {value},");
            }
            (
                format!("pub struct {name} {{\n{declared}}}"),
                format!("Self {{\n{built}        }}"),
            )
        };
        format!(
            "\n/// {}\n{}\n{allow}{declaration}\n\
             \n\
             impl {name} {{\n    \
             fn read_flat(__s: {FLAT}::FlatStruct<'_>) -> Result<Self, {FLAT}::FlatError> {{\n        \
             Ok({built})\n    \
             }}\n\
             }}\n{}",
            origin_doc(&crossing.origin),
            self.derive(name),
            self.withheld_debug(name)
        )
    }

    /// The expression reading a struct's value of the mapping at the
    /// offset `at` of the struct `__s`, one element `size` bytes.
    fn inline_read(&mut self, mapped: &Mapped, at: usize, size: usize, place: &str) -> String {
        let quoted = rust_string_content(place);
        match mapped {
            Mapped::Scalar { scalar, width } => {
                let read = format!("__s.scalar::<{}>({at})?", scalar.rust());
                match width {
                    Width::Exact => read,
                    Width::Usize => format!("{FLAT}::narrow::<usize, u64>({read}, \"{quoted}\")?"),
                    Width::Isize => format!("{FLAT}::narrow::<isize, i64>({read}, \"{quoted}\")?"),
                }
            }
            Mapped::Enum { ident, repr } => {
                format!("{ident}::of(__s.scalar::<{}>({at})?)?", repr.rust())
            }
            Mapped::Struct { ident } => {
                format!("{ident}::read_flat(__s.structure({at}, {size})?)?")
            }
            Mapped::Newtype { ident, inner } => {
                format!("{ident}({})", self.inline_read(inner, at, size, place))
            }
            Mapped::Bytes(Seq::Array { len: Some(len) }) => {
                let items: Vec<String> = (0..*len)
                    .map(|index| format!("__s.scalar::<u8>({})?", at + index))
                    .collect();
                format!("[{}]", items.join(", "))
            }
            Mapped::Seq {
                seq: Seq::Array { len: Some(len) },
                inner,
                entry: None,
            } => {
                let items: Vec<String> = (0..*len)
                    .map(|index| self.inline_read(inner, at + index * size, size, place))
                    .collect();
                format!("[{}]", items.join(", "))
            }
            _ => {
                self.unreadable(place, "a value of no fixed size in a struct")
                    .code
            }
        }
    }

    /// The bytes the schema's struct `name` takes.
    fn struct_size(&mut self, name: &str) -> usize {
        match self.schema.get(name).map(|crossing| &crossing.shape) {
            Some(Shape::Struct(layout)) => layout.size,
            _ => {
                self.problems.push(format!(
                    "the schema holds no struct `{name}` the Rust typed layer reads"
                ));
                0
            }
        }
    }

    /// The fields of the schema's table `table`.
    fn table_fields(&mut self, table: &str) -> &'a [Field] {
        let schema = self.schema;
        match schema.get(table).map(|crossing| &crossing.shape) {
            Some(Shape::Table(fields)) => fields,
            _ => {
                self.problems.push(format!(
                    "the schema holds no table `{table}` the Rust typed layer reads"
                ));
                &[]
            }
        }
    }

    /// The field `name` of the helper table `table`, which a value is read
    /// through.
    fn helper_field(&mut self, table: &str, name: &str) -> Option<&'a Field> {
        let found = self
            .table_fields(table)
            .iter()
            .find(|field| field.name == name);
        if found.is_none() {
            self.problems.push(format!(
                "the schema holds no field `{table}.{name}` the Rust typed layer reads"
            ));
        }
        found
    }

    /// The Rust type a value of the mapping is.
    fn typed(&mut self, mapped: &Mapped) -> String {
        match mapped {
            Mapped::Scalar { scalar, width } => match width {
                Width::Exact => scalar.rust().to_string(),
                Width::Usize => "usize".to_string(),
                Width::Isize => "isize".to_string(),
            },
            Mapped::Enum { ident, .. }
            | Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
            | Mapped::Worded { phrase: ident, .. }
            | Mapped::Newtype { ident, .. } => ident.to_string(),
            Mapped::Text(_) => "String".to_string(),
            Mapped::Bytes(Seq::Array { len: Some(len) }) => format!("[u8; {len}]"),
            Mapped::Bytes(_) => "Vec<u8>".to_string(),
            Mapped::Uuid => "[u8; 16]".to_string(),
            Mapped::Unit => "()".to_string(),
            Mapped::Option { inner, .. } => format!("Option<{}>", self.typed(inner)),
            Mapped::Seq { seq, inner, .. } => {
                let element = self.typed(inner);
                match seq {
                    Seq::HashSet | Seq::BTreeSet => {
                        if !self.is_ordered(inner) {
                            self.problems.push(format!(
                                "a set of `{element}` holds a float: the Rust typed layer holds \
                                 a set in its elements' order"
                            ));
                        }
                        format!("::std::collections::BTreeSet<{element}>")
                    }
                    Seq::Array { len: Some(len) } => format!("[{element}; {len}]"),
                    _ => format!("Vec<{element}>"),
                }
            }
            Mapped::Map { key, value, .. } => {
                let key_type = self.typed(key);
                if !self.is_ordered(key) {
                    self.problems.push(format!(
                        "a map keyed by `{key_type}` holds a float in its key: the Rust typed \
                         layer holds a map in its keys' order"
                    ));
                }
                format!(
                    "::std::collections::BTreeMap<{key_type}, {}>",
                    self.typed(value)
                )
            }
            Mapped::Tuple { name, items } => {
                if self.big_tuples.contains(name.as_str()) {
                    return name.clone();
                }
                let items: Vec<String> = items.iter().map(|item| self.typed(item)).collect();
                match items.as_slice() {
                    [one] => format!("({one},)"),
                    _ => format!("({})", items.join(", ")),
                }
            }
            Mapped::Indirect { via, inner } => {
                let inner = self.typed(inner);
                match via {
                    Indirection::Box | Indirection::Arc | Indirection::Rc => {
                        format!("Box<{inner}>")
                    }
                    Indirection::Ref | Indirection::Cow => inner,
                }
            }
            Mapped::Absent => {
                self.problems.push(
                    "a type without values where the Rust typed layer holds a value".to_string(),
                );
                "()".to_string()
            }
        }
    }

    /// The expression reading the field from the table `owner` (a
    /// `FlatTable`), named `at` where it fails.
    fn read_field(&mut self, field: &Field, owner: &str, at: &str, vars: &mut usize) -> Read {
        let voffset = field.voffset();
        let raw = match &field.flat {
            FlatType::Scalar(scalar) | FlatType::Enum(_, scalar) => Raw::Scalar(format!(
                "{owner}.scalar::<{}>({voffset}, {})?",
                scalar.rust(),
                scalar_default(*scalar)
            )),
            FlatType::String => Raw::Reference(format!("{owner}.string({voffset})?")),
            FlatType::Bytes => Raw::Reference(format!("{owner}.bytes({voffset})?")),
            FlatType::Table(_) => Raw::Reference(format!("{owner}.table({voffset})?")),
            FlatType::Struct(name) => Raw::Reference(format!(
                "{owner}.structure({voffset}, {})?",
                self.struct_size(name)
            )),
            FlatType::Union(_) => Raw::Reference(format!(
                "{owner}.union({}, {voffset})?",
                field.type_voffset()
            )),
            FlatType::Vector(_) => Raw::Reference(format!("{owner}.vector({voffset})?")),
        };
        self.value(&field.mapped, raw, at, vars)
    }

    /// The expression of the layer's type of the mapping, read from `raw`.
    fn value(&mut self, mapped: &Mapped, raw: Raw, at: &str, vars: &mut usize) -> Read {
        let quoted = rust_string_content(at);
        match mapped {
            Mapped::Scalar { width, .. } => {
                let Raw::Scalar(code) = raw else {
                    return self.unreadable(at, "a scalar as a reference");
                };
                match width {
                    Width::Exact => Read::plain(code),
                    Width::Usize => Read::plain(format!(
                        "{FLAT}::narrow::<usize, u64>({code}, \"{quoted}\")?"
                    )),
                    Width::Isize => Read::plain(format!(
                        "{FLAT}::narrow::<isize, i64>({code}, \"{quoted}\")?"
                    )),
                }
            }
            Mapped::Enum { ident, .. } => {
                let Raw::Scalar(code) = raw else {
                    return self.unreadable(at, "an enum as a reference");
                };
                Read::call(&format!("{ident}::of"), &code, true)
            }
            Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
            | Mapped::Worded { phrase: ident, .. } => {
                let present = self.present(raw, at);
                Read::call(&format!("{ident}::read_flat"), &present, true)
            }
            Mapped::Text(_) => Read::plain(format!("{}.to_string()", self.present(raw, at))),
            Mapped::Bytes(Seq::Array { len: Some(len) }) => Read::plain(format!(
                "{FLAT}::byte_array::<{len}>({}, \"{quoted}\")?",
                self.present(raw, at)
            )),
            Mapped::Bytes(_) => Read::plain(format!("{}.to_vec()", self.present(raw, at))),
            Mapped::Uuid => Read::plain(format!(
                "{FLAT}::byte_array::<16>({}, \"{quoted}\")?",
                self.present(raw, at)
            )),
            Mapped::Unit => match raw {
                Raw::Present(_) => Read::plain("()".to_string()),
                raw => Read::plain(format!("{{ let _ = {}; }}", self.present(raw, at))),
            },
            Mapped::Newtype { ident, inner } => {
                let argument = raw_code(&raw).to_string();
                let read = self.value(inner, raw, at, vars);
                if read.code == argument {
                    Read::call(&ident.to_string(), &argument, false)
                } else {
                    Read::plain(format!("{ident}({})", read.code))
                }
            }
            Mapped::Indirect { via, inner } => {
                let argument = raw_code(&raw).to_string();
                let read = self.value(inner, raw, at, vars);
                match via {
                    Indirection::Box | Indirection::Arc | Indirection::Rc => {
                        if read.code == argument {
                            Read::call("Box::new", &argument, false)
                        } else {
                            Read::plain(format!("Box::new({})", read.code))
                        }
                    }
                    Indirection::Ref | Indirection::Cow => read,
                }
            }
            Mapped::Option { inner, wrapper } => {
                let Raw::Reference(code) = raw else {
                    return self.unreadable(at, "an `Option` that is no absent field");
                };
                let var = next_var("__x", vars);
                let read = match wrapper {
                    Some(wrapper) => {
                        let Some(content) = self.helper_field(wrapper, "value") else {
                            return self.unreadable(at, "an `Option` without its wrapper");
                        };
                        self.read_field(content, &var, at, vars)
                    }
                    None => self.value(inner, Raw::Present(var.clone()), at, vars),
                };
                match (read.call_on(&var), read.code.strip_suffix('?')) {
                    (Some(function), Some(_)) => {
                        Read::plain(format!("{code}.map({function}).transpose()?"))
                    }
                    (Some(function), None) => Read::plain(format!("{code}.map({function})")),
                    (None, Some(result)) => {
                        Read::plain(format!("{code}.map(|{var}| {result}).transpose()?"))
                    }
                    (None, None) if read.fails() => Read::plain(format!(
                        "match {code} {{ Some({var}) => Some({}), None => None }}",
                        read.code
                    )),
                    (None, None) => Read::plain(format!("{code}.map(|{var}| {})", read.code)),
                }
            }
            Mapped::Seq { seq, inner, entry } => {
                let present = self.present(raw, at);
                let at = format!("{at}[]");
                let var = next_var("__x", vars);
                // A vector of structs is read as an iterator over its block.
                let mut iterated = false;
                let (elements, read) = match entry {
                    Some(entry) => {
                        let Some(content) = self.helper_field(entry, "value") else {
                            return self.unreadable(&at, "a vector without its entry");
                        };
                        (
                            format!("{present}.tables()?"),
                            self.read_field(content, &var, &at, vars),
                        )
                    }
                    None => match inner.flat() {
                        Some(FlatType::Scalar(scalar) | FlatType::Enum(_, scalar)) => (
                            format!("{present}.scalars::<{}>()?", scalar.rust()),
                            self.value(inner, Raw::Scalar(var.clone()), &at, vars),
                        ),
                        Some(FlatType::String) => (
                            format!("{present}.strings()?"),
                            self.value(inner, Raw::Present(var.clone()), &at, vars),
                        ),
                        Some(FlatType::Table(_)) => (
                            format!("{present}.tables()?"),
                            self.value(inner, Raw::Present(var.clone()), &at, vars),
                        ),
                        Some(FlatType::Struct(name)) => {
                            iterated = true;
                            (
                                format!("{present}.structs({})?", self.struct_size(&name)),
                                self.value(inner, Raw::Present(var.clone()), &at, vars),
                            )
                        }
                        _ => return self.unreadable(&at, "an element no vector holds"),
                    },
                };
                let iter = if iterated {
                    elements.clone()
                } else {
                    format!("{elements}.into_iter()")
                };
                let target = match seq {
                    Seq::HashSet | Seq::BTreeSet => "::std::collections::BTreeSet<_>",
                    _ => "Vec<_>",
                };
                let collected = if read.code == var {
                    if target == "Vec<_>" && !iterated {
                        elements
                    } else {
                        format!("{iter}.collect::<{target}>()")
                    }
                } else {
                    let mapping = match (read.call_on(&var), read.code.strip_suffix('?')) {
                        (Some(function), _) => function.to_string(),
                        (None, Some(result)) => format!("|{var}| {result}"),
                        (None, None) if read.fails() => format!(
                            "|{var}| -> Result<_, {FLAT}::FlatError> {{ Ok({}) }}",
                            read.code
                        ),
                        (None, None) => format!("|{var}| {}", read.code),
                    };
                    if read.fails() {
                        format!(
                            "{iter}.map({mapping}).collect::<Result<{target}, \
                             {FLAT}::FlatError>>()?"
                        )
                    } else {
                        format!("{iter}.map({mapping}).collect::<{target}>()")
                    }
                };
                match seq {
                    Seq::Array { len: Some(len) } => Read::plain(format!(
                        "{FLAT}::array_of::<_, {len}>({collected}, \"{}\")?",
                        rust_string_content(&at)
                    )),
                    _ => Read::plain(collected),
                }
            }
            Mapped::Map { entry, .. } => {
                let present = self.present(raw, at);
                let (Some(key_field), Some(value_field)) = (
                    self.helper_field(entry, "key"),
                    self.helper_field(entry, "value"),
                ) else {
                    return self.unreadable(at, "a map without its entry");
                };
                let var = next_var("__e", vars);
                let key = self.read_field(key_field, &var, &format!("{at}.key"), vars);
                let value = self.read_field(value_field, &var, &format!("{at}.value"), vars);
                Read::plain(format!(
                    "{present}.tables()?.into_iter().map(|{var}| -> Result<_, {FLAT}::FlatError> \
                     {{ Ok(({}, {})) }}).collect::<Result<::std::collections::BTreeMap<_, _>, \
                     {FLAT}::FlatError>>()?",
                    key.code, value.code
                ))
            }
            Mapped::Tuple { name, .. } => {
                let present = self.present(raw, at);
                let var = next_var("__t", vars);
                let fields = self.table_fields(name);
                let values: Vec<String> = fields
                    .iter()
                    .map(|field| {
                        self.read_field(field, &var, &format!("{at}.{}", field.name), vars)
                            .code
                    })
                    .collect();
                let built = if self.big_tuples.contains(name.as_str()) {
                    format!("{name}({})", values.join(", "))
                } else {
                    match values.as_slice() {
                        [one] => format!("({one},)"),
                        _ => format!("({})", values.join(", ")),
                    }
                };
                Read::plain(format!("{{ let {var} = {present}; {built} }}"))
            }
            Mapped::Absent => self.unreadable(at, "a type without values"),
        }
    }

    /// A reference read present: what the core always writes, missing
    /// where the buffer lacks it.
    fn present(&mut self, raw: Raw, at: &str) -> String {
        match raw {
            Raw::Reference(code) => {
                format!("present({code}, \"{}\")?", rust_string_content(at))
            }
            Raw::Present(code) => code,
            Raw::Scalar(code) => {
                self.unreadable(at, "a scalar as a reference");
                code
            }
        }
    }

    /// A value the schema never holds where the layer found it – a problem,
    /// the mapping and the layer disagreeing.
    fn unreadable(&mut self, at: &str, what: &str) -> Read {
        self.problems.push(format!(
            "`{at}`: the Rust typed layer cannot read {what} here"
        ));
        Read::plain("unreachable!()".to_string())
    }
}

/// The fields of the schema's table `table`; none where it holds none (a
/// problem [`Layer::table_fields`] notes where the layer reads it).
fn schema_fields<'s>(schema: &'s Schema, table: &str) -> &'s [Field] {
    match schema.get(table).map(|crossing| &crossing.shape) {
        Some(Shape::Table(fields)) => fields,
        _ => &[],
    }
}

/// Whether the fields are a tuple struct's or a tuple variant's: read and
/// built by position.
pub(crate) fn is_positional(fields: &[Field]) -> bool {
    !fields.is_empty()
        && fields
            .iter()
            .all(|field| matches!(field.member, Some(syn::Member::Unnamed(_))))
}

/// Whether a struct's fields are a tuple struct's: read and built by
/// position.
fn is_positional_struct(fields: &[StructField]) -> bool {
    !fields.is_empty()
        && fields
            .iter()
            .all(|field| matches!(field.member, syn::Member::Unnamed(_)))
}

/// The code a value is read from.
fn raw_code(raw: &Raw) -> &str {
    match raw {
        Raw::Scalar(code) | Raw::Reference(code) | Raw::Present(code) => code,
    }
}

/// Whether the named type `from` holds itself by value.
fn reaches(holds: &BTreeMap<String, BTreeSet<String>>, from: &str) -> bool {
    let mut seen = BTreeSet::new();
    let mut queue: Vec<&str> = holds
        .get(from)
        .map(|held| held.iter().map(String::as_str).collect())
        .unwrap_or_default();
    while let Some(next) = queue.pop() {
        if next == from {
            return true;
        }
        if !seen.insert(next) {
            continue;
        }
        if let Some(held) = holds.get(next) {
            queue.extend(held.iter().map(String::as_str));
        }
    }
    false
}

/// A scalar's default, which an absent field reads as.
fn scalar_default(scalar: Scalar) -> &'static str {
    match scalar {
        Scalar::Bool => "false",
        Scalar::F32 | Scalar::F64 => "0.0",
        _ => "0",
    }
}

/// Text inside a Rust string literal: `\` and `"` escaped.
fn rust_string_content(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Where a Rust shell's build writes the typed layer: the file `rust`
/// (in `OUT_DIR`), reading and writing with the module at the path `flat`
/// (`app_wiring::flat`).
#[derive(Debug, Clone, Copy)]
pub struct RustFiles<'p> {
    pub rust: &'p Path,
    pub flat: &'p str,
}

/// Writes the schema's Rust typed layer, unless the file holds that
/// content already – an unchanged schema leaves cargo's timestamps alone.
/// Returns its path.
///
/// # Errors
/// What [`emit_rust`] refuses, a file that cannot be written.
pub fn write_rust(schema: &Schema, files: &RustFiles) -> Result<PathBuf, WriteError> {
    let layer = emit_rust(schema, files.flat).map_err(WriteError::Schema)?;
    write(files.rust, &layer)?;
    Ok(files.rust.to_path_buf())
}
