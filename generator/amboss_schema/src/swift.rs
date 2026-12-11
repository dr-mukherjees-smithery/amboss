//! The Swift typed layer beside `flatc --swift`'s code: what a shell reads
//! as Swift values, each read at once, and what it sends, written from
//! them (`swift/write.rs`).
//!
//! flatc's Swift reads lazily through an accessor per field, hands an
//! enum's value it does not know as the enum's first case and a union's
//! member as none, and keeps a table's position private. So the layer
//! uses flatc's code to verify a buffer only – its bounds, its alignment,
//! its union members, which FlatBuffers' reads never check – and reads
//! the verified tables itself, through FlatBuffers' `Table` at the
//! schema's voffsets, into values of its own:
//!
//! | schema | Swift |
//! |---|---|
//! | table | a `struct` of the same name, a `let` per field (lowerCamel), a memberwise `init`, `init(_ buffer:)` and `init(_ bytes:)` reading the table a buffer is rooted in |
//! | struct | a `struct` of the same name, a `let` per field, a memberwise `init` – one that throws `AmbossValueError.wrongLength` where an array holds another length than its own; read inline at its position in the verified buffer, each field at its offset, an array as `[T]` |
//! | union | an `enum`, a case per member holding the member's fields (labelled, but a tuple variant's), `indirect` where it holds itself |
//! | enum | an `enum` of its scalar's raw values, its cases lowerCamel |
//! | newtype | a `struct` of its name, `RawRepresentable` over its inner type |
//! | `Option<T>` | `T?` (a `UInt32?` from a scalar's wrapper table) |
//! | `[T]`, a set, a map | `[T]`, `Set<T>`, `[K: V]` |
//! | tuple, `()` | a `struct` of the tuple's table (`field0`, …), `Unit` |
//! | `[ubyte]`, `string` | `[UInt8]`, `String` |
//!
//! Every type is `Sendable` and `Hashable`; Swift's tuples and `()` are
//! neither, so a tuple is a struct. A withheld one (`#[amboss::withheld]`)
//! describes, debug-describes and mirrors itself as its name and
//! "withheld", so `print`, `dump` and what holds it print no value of it.
//! Reading is eager: a value holds no
//! buffer, and what the bytes hold that this build cannot take – an enum's
//! value or a union's member it does not know, a reference the Rust writer
//! always writes and the buffer lacks, a string that is no UTF-8 – throws
//! `AmbossReadError` while it is read, never a default. An `Option`'s
//! wrapper table and an entry table are folded into the values that hold
//! them.
//!
//! The layer sits in the module of flatc's code, its types beside flatc's:
//! it names Swift's and FlatBuffers' types qualified (`Swift.String`,
//! `FlatBuffers.Table`), and refuses an app's type that would hide one
//! flatc's code names bare. Its names are flatc 25.9.23's
//! ([`flatc_swift_type`], [`flatc_swift_field`]) and its own
//! ([`swift_field`], [`swift_case`]); the output is the same bytes for the
//! same schema.

mod names;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub use names::{flatc_swift_case, flatc_swift_field, flatc_swift_type, swift_case, swift_field};

use names::{flatc_escapes, swift_label, swift_type};

use crate::crossing::{CrossingType, Field, FlatType, Origin, Shape, StructLayout, UnionMember};
use crate::emit::{emit_fbs, group};
use crate::files::{WriteError, stem, write};
use crate::mapping::{Mapped, Scalar, Seq, UNIT};
use crate::refusal::{Language, Refusal, Subject, alike, written};
use crate::walk::{Reading, next_var, origin_doc};
use crate::{Schema, SchemaError};

/// Whether flatc 25.9.23's Swift code does not compile with a field named
/// `name` – a union's where `union` –, so the `.fbs` renames it: a union
/// named as a keyword flatc escapes (`left`, `in`), whose verifier visits
/// the type at `<name>_Type` (`left_Type`), which flatc never declares (it
/// declares `leftType`).
pub(crate) fn flatc_breaks_on(name: &str, union: bool) -> bool {
    union && flatc_escapes(name)
}

/// The file `flatc --swift` writes the code of `<stem>.fbs` into.
pub fn flatc_swift_file(stem: &str) -> String {
    format!("{stem}_generated.swift")
}

/// The error reading throws for bytes this build cannot take.
pub const READ_ERROR: &str = "AmbossReadError";

/// The error a struct's `init` throws for an array of another length: the
/// layer's, declared where a struct holds an array.
pub const VALUE_ERROR: &str = "AmbossValueError";

/// The error [`VALUE_ERROR`] names, declared once where a struct of the
/// schema holds an array: flatc's struct holds exactly its length, so a
/// value of another is refused where it is made, never written.
const VALUE_ERROR_DECLARED: &str = r#"
/// Why a value of the layer could not be made: a struct's array holds
/// exactly its length, inline.
public enum AmbossValueError: Swift.Error, Swift.Sendable, Swift.Hashable {
  /// The array at `at` holds `found` values, not `expected`.
  case wrongLength(at: Swift.String, expected: Swift.Int, found: Swift.Int)
}
"#;

/// The members that withhold a type's values: no field and no case of a
/// withheld type may be named as one.
const WITHHOLDING: &[&str] = &["description", "debugDescription", "customMirror"];

/// The modules the layer names its types by: no type may hide them.
const MODULES: &[&str] = &["Swift", "FlatBuffers"];

/// The types flatc's Swift code names bare – Swift's and FlatBuffers' –:
/// an app's type of the name, in the same module, would hide it.
const FLATC_NAMES: &[&str] = &[
    "Bool",
    "ByteBuffer",
    "CodingKey",
    "Double",
    "Encodable",
    "Encoder",
    "Enum",
    "FlatBufferBuilder",
    "FlatBufferObject",
    "FlatBuffersVersion_25_9_23",
    "FlatbuffersInitializable",
    "Float32",
    "ForwardOffset",
    "Int",
    "Int16",
    "Int32",
    "Int64",
    "Int8",
    "MemoryLayout",
    "NativeObject",
    "NativeStruct",
    "ObjectAPIPacker",
    "Offset",
    "SOffset",
    "String",
    "Struct",
    "Table",
    "UInt",
    "UInt16",
    "UInt32",
    "UInt64",
    "UInt8",
    "UOffset",
    "UnionEnum",
    "UnsafeRawBufferPointer",
    "VOffset",
    "Vector",
    "Verifiable",
    "Verifier",
];

/// The Swift typed layer of the schema, beside flatc's code (the file
/// `readers`, [`flatc_swift_file`], compiled into the same module).
///
/// # Errors
/// A name the layer cannot give Swift: two fields, two cases or two
/// functions of one name in Swift or in flatc's code, a field the layer's
/// own names would take (`__…`), a withheld type's field or case named as a
/// member that withholds its values, a type that would hide a type flatc's
/// code or the layer names, a struct holding itself by value.
pub fn emit_swift(schema: &Schema, readers: &str) -> Result<String, SchemaError> {
    let (layer, out) = emitted(schema, readers);
    written(out, layer.problems, layer.refused)
}

/// The names the layer, or flatc's code beside it, cannot give Swift.
pub(crate) fn refused(schema: &Schema) -> Vec<Refusal> {
    emitted(schema, "").0.refused
}

fn emitted<'s>(schema: &'s Schema, readers: &str) -> (Layer<'s>, String) {
    let mut layer = Layer::new(schema);
    let mut out = format!(
        "// Generated by Amboss from the app's Rust types: do not edit.\n\
         //\n\
         // The typed layer beside flatc's code ({}), in its module.\n\
         \n\
         #if canImport(Common)\n\
         import Common\n\
         #endif\n\
         \n\
         import FlatBuffers\n\
         {HELPERS}",
        readers.replace('\n', " ")
    );
    let mut types = String::new();
    let mut sorted: Vec<&CrossingType> = schema.types.iter().collect();
    sorted.sort_by(|a, b| (group(a), &a.name).cmp(&(group(b), &b.name)));
    for crossing in sorted {
        match &crossing.shape {
            Shape::Enum { repr, variants } => {
                layer.check_type_name(&crossing.name, Subject::of(crossing));
                types.push_str(&layer.enumeration(crossing, *repr, variants));
            }
            Shape::Union(members) => {
                layer.check_type_name(&crossing.name, Subject::of(crossing));
                types.push_str(&layer.union(crossing, members));
            }
            Shape::Table(fields) => {
                layer.check_flatc_fields(crossing, fields);
                if layer.has_struct(&crossing.name) {
                    layer.check_type_name(&crossing.name, Subject::of(crossing));
                    types.push_str(&layer.table(crossing, fields));
                }
            }
            Shape::Struct(layout) => {
                layer.check_type_name(&crossing.name, Subject::of(crossing));
                types.push_str(&layer.structure(crossing, layout));
            }
        }
    }
    if layer.length_checked {
        out.push_str(VALUE_ERROR_DECLARED);
    }
    out.push_str(&types);
    let sent = write::Writer::new(schema, &mut layer).emit();
    for (name, representation) in layer.newtypes.clone() {
        layer.check_type_name(&name, Subject::newtype(&name));
        let tipe = swift_type(&name);
        let _ = write!(
            out,
            "\n/// The Rust newtype `{name}`.\n\
             public struct {tipe}: Swift.RawRepresentable, Swift.Sendable, Swift.Hashable {{\n  \
             public let rawValue: {representation}\n\n  \
             public init(rawValue: {representation}) {{\n    \
             self.rawValue = rawValue\n  \
             }}\n\
             }}\n{}",
            layer.withheld(&name)
        );
    }
    out.push_str(&sent);
    (layer, out)
}

/// The helpers the layer reads with: private to its file.
const HELPERS: &str = r#"
/// Why a value could not be read from its bytes: bytes of a newer build,
/// or malformed ones. Bytes flatc's verifier refuses throw its
/// `FlatBuffers.FlatbuffersErrors` instead.
public enum AmbossReadError: Swift.Error, Swift.Sendable, Swift.Hashable {
  /// A reference the Rust writer always writes is missing.
  case missing(at: Swift.String)
  /// A string's bytes are no UTF-8.
  case notText(at: Swift.String)
  /// An enum's value or a union's member this build does not know.
  case unknown(at: Swift.String, value: Swift.Int)
}

/// A table of a verified buffer, its fields read at the schema's voffsets.
fileprivate struct _Table {
  let flat: FlatBuffers.Table

  init(_ flat: FlatBuffers.Table) {
    self.flat = flat
  }

  /// The scalar at `voffset`: `zero` where the table lacks it, as the Rust
  /// reader reads it.
  func scalar<T>(_ voffset: Swift.Int32, _ zero: T) -> T {
    let o = flat.offset(voffset)
    return o == 0 ? zero : flat.readBuffer(of: T.self, at: o)
  }

  /// The string at `voffset`, `nil` where the table lacks it.
  func string(_ voffset: Swift.Int32, _ at: Swift.String) throws -> Swift.String? {
    let o = flat.offset(voffset)
    if o == 0 { return nil }
    return try _text(flat.string(at: o), at)
  }

  /// The vector of scalars at `voffset`.
  func scalars<T>(_ voffset: Swift.Int32, _ type: T.Type) -> [T]? {
    flat.getVector(at: voffset)
  }

  /// Where the struct at `voffset` lies in the buffer, `nil` where the
  /// table lacks it.
  func structure(_ voffset: Swift.Int32) -> Swift.Int32? {
    let o = flat.offset(voffset)
    return o == 0 ? nil : o &+ flat.position
  }

  /// The scalar at `position` of the buffer: a struct's field.
  func at<T>(_ position: Swift.Int32, _ type: T.Type) -> T {
    flat.directRead(of: T.self, offset: position)
  }

  /// The vector of structs of `size` bytes at `voffset`, each read by
  /// `read` at its position.
  func structs<E>(
    _ voffset: Swift.Int32, _ size: Swift.Int32, _ read: (Swift.Int32) throws -> E
  ) rethrows -> [E]? {
    let o = flat.offset(voffset)
    if o == 0 { return nil }
    let start = flat.vector(at: o)
    return try (0..<flat.vector(count: o)).map { try read(start &+ $0 &* size) }
  }

  /// The table at `voffset`.
  func table(_ voffset: Swift.Int32) -> _Table? {
    let o = flat.offset(voffset)
    if o == 0 { return nil }
    return _Table(FlatBuffers.Table(bb: flat.bb, position: flat.indirect(o &+ flat.position)))
  }

  /// The vector of strings at `voffset`.
  func strings(_ voffset: Swift.Int32, _ at: Swift.String) throws -> [Swift.String]? {
    try elements(voffset) { try _text(flat.directString(at: $0), at) }
  }

  /// The vector of tables at `voffset`, each read by `read`.
  func tables<E>(_ voffset: Swift.Int32, _ read: (_Table) throws -> E) rethrows -> [E]? {
    try elements(voffset) {
      try read(_Table(FlatBuffers.Table(bb: flat.bb, position: flat.indirect($0))))
    }
  }

  /// The vector of references at `voffset`, each element read by `read` at
  /// its position.
  private func elements<E>(_ voffset: Swift.Int32, _ read: (Swift.Int32) throws -> E) rethrows -> [E]? {
    let o = flat.offset(voffset)
    if o == 0 { return nil }
    let start = flat.vector(at: o)
    return try (0..<flat.vector(count: o)).map { try read(start &+ $0 &* 4) }
  }
}

/// A table at a buffer's root: FlatBuffers hands its position to an
/// object it makes, and flatc's objects keep it private.
fileprivate struct _Root: FlatBuffers.FlatBufferObject {
  let flat: FlatBuffers.Table

  init(_ bb: FlatBuffers.ByteBuffer, o: Swift.Int32) {
    flat = FlatBuffers.Table(bb: bb, position: o)
  }

  var __buffer: FlatBuffers.ByteBuffer! { flat.bb }
}

/// The table `buffer` is rooted in, once flatc's verifier of `root` checked
/// the buffer: FlatBuffers' reads check no bound. The verifier takes at
/// least its default 1,000,000 tables, or one per 4 bytes of the buffer –
/// a table's own offset to its vtable, the fewest bytes a table takes –,
/// as the Rust reader does: a large buffer of small tables is read, the
/// check stays linear in the buffer.
fileprivate func _root<Root: FlatBuffers.FlatBufferObject & FlatBuffers.Verifiable>(
  _ buffer: FlatBuffers.ByteBuffer, _ root: Root.Type
) throws -> _Table {
  var buffer = buffer
  let options = FlatBuffers.VerifierOptions(
    maxTableCount: Swift.max(1_000_000, FlatBuffers.UOffset(clamping: buffer.capacity / 4))
  )
  let _: Root = try FlatBuffers.getCheckedRoot(byteBuffer: &buffer, options: options)
  let checked: _Root = FlatBuffers.getRoot(byteBuffer: &buffer)
  return _Table(checked.flat)
}

/// `value`, which the Rust writer always writes: bytes without it are
/// malformed.
fileprivate func _present<T>(_ value: T?, _ at: Swift.String) throws -> T {
  guard let value else { throw AmbossReadError.missing(at: at) }
  return value
}

/// `text`, a string's bytes as UTF-8.
fileprivate func _text(_ text: Swift.String?, _ at: Swift.String) throws -> Swift.String {
  guard let text else { throw AmbossReadError.notText(at: at) }
  return text
}

/// The case of `type` the raw value `raw` names – one this build does not
/// know is bytes of a newer build: reading it fails, as the Rust reader
/// refuses it.
fileprivate func _known<E: Swift.RawRepresentable>(
  _ type: E.Type, _ raw: E.RawValue, _ at: Swift.String
) throws -> E where E.RawValue: Swift.BinaryInteger {
  guard let value = E(rawValue: raw) else {
    throw AmbossReadError.unknown(at: at, value: Swift.Int(raw))
  }
  return value
}
"#;

/// A Swift expression, and whether it calls what throws outside a closure
/// of its own – the statement holding it then needs `try`.
struct Expr {
    code: String,
    throws: bool,
}

impl Expr {
    fn plain(code: String) -> Self {
        Self {
            code,
            throws: false,
        }
    }

    fn throwing(code: String) -> Self {
        Self { code, throws: true }
    }

    /// The expression as a statement's or a closure's whole: `try` before
    /// it where it throws.
    fn tried(&self) -> String {
        if self.throws {
            format!("try {}", self.code)
        } else {
            self.code.clone()
        }
    }
}

/// The doc line of a type: the Rust it stands for.
fn doc(origin: &Origin) -> String {
    format!("/// {}\n", origin_doc(origin))
}

struct Layer<'a> {
    schema: &'a Schema,
    /// The helper tables folded into the values holding them, and the
    /// unions each table is a member of: a case of the union's enum, no
    /// struct.
    reading: Reading<'a>,
    /// The helper tables that are a struct all the same: a tuple's, `()`'s
    /// – Swift's tuples and `()` are not `Hashable`.
    tuples: BTreeSet<&'a str>,
    /// Each newtype's representation type.
    newtypes: BTreeMap<String, String>,
    /// The unions that hold themselves by value: `indirect`.
    indirect: BTreeSet<String>,
    /// Whether a struct's `init` checks an array's length: the layer then
    /// declares [`VALUE_ERROR`].
    length_checked: bool,
    problems: Vec<String>,
    refused: Vec<Refusal>,
}

impl<'a> Layer<'a> {
    fn new(schema: &'a Schema) -> Self {
        let mut tuples = BTreeSet::new();
        for crossing in &schema.types {
            if let Shape::Table(fields) = &crossing.shape {
                for field in fields {
                    tuples_of(&field.mapped, &mut tuples);
                }
            }
        }
        let mut layer = Self {
            schema,
            reading: Reading::of(schema),
            tuples,
            newtypes: BTreeMap::new(),
            indirect: BTreeSet::new(),
            length_checked: false,
            problems: Vec::new(),
            refused: Vec::new(),
        };
        layer.value_cycles();
        layer
    }

    /// Whether the table is a struct of its own: neither folded into the
    /// value holding it nor a case of a union's enum.
    fn has_struct(&self, table: &str) -> bool {
        (!self.reading.folded.contains(table) || self.tuples.contains(table))
            && !self.reading.member_of.contains_key(table)
    }

    /// A Swift value type holds its fields inline – an `Option`'s too –,
    /// so one holding itself has no size: a union on such a cycle is
    /// `indirect`, a cycle of structs alone is refused.
    fn value_cycles(&mut self) {
        let mut holds: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut unions = BTreeSet::new();
        for crossing in &self.schema.types {
            let mut held = BTreeSet::new();
            match &crossing.shape {
                Shape::Table(fields) if self.has_struct(&crossing.name) => {
                    for field in fields {
                        held_by_value(&field.mapped, &mut held, &mut holds);
                    }
                }
                Shape::Union(members) => {
                    unions.insert(crossing.name.clone());
                    for member in members {
                        if let Some(Shape::Table(fields)) =
                            self.schema.get(&member.table).map(|table| &table.shape)
                        {
                            for field in fields {
                                held_by_value(&field.mapped, &mut held, &mut holds);
                            }
                        }
                    }
                }
                Shape::Table(_) | Shape::Enum { .. } | Shape::Struct(_) => continue,
            }
            holds.entry(crossing.name.clone()).or_default().extend(held);
        }
        for union in &unions {
            if reaches(&holds, union, union, &BTreeSet::new()) {
                self.indirect.insert(union.clone());
            }
        }
        for name in holds.keys() {
            if !unions.contains(name) && reaches(&holds, name, name, &unions) {
                self.problems.push(format!(
                    "`{name}` holds itself by value (through an `Option`, a `Box` or a newtype): \
                     a Swift struct cannot; hold it in a `Vec` or a data enum"
                ));
            }
        }
    }

    /// The name of a type the layer declares. (None begins as flatc's Swift
    /// types do, with `amboss_`: the schema has no type in lower case.)
    fn check_type_name(&mut self, name: &str, subject: Subject) {
        let mut taken = |why: String| {
            self.refused
                .push(Refusal::taken(subject.clone(), Language::Swift, why));
        };
        if MODULES.contains(&name) {
            taken(format!(
                "the Swift typed layer names types by the module `{name}`"
            ));
        }
        if FLATC_NAMES.contains(&name) {
            taken(format!(
                "flatc's Swift code names Swift's or FlatBuffers' `{name}`, which the type would \
                 hide"
            ));
        }
        if name == READ_ERROR || name == VALUE_ERROR {
            taken("the Swift typed layer's error is named so".to_string());
        }
        if name.starts_with('_') {
            taken("the Swift typed layer's own names begin with `_`".to_string());
        }
    }

    /// No two properties flatc's Swift reader writes for the table's fields –
    /// of their names in the `.fbs` – share a name: a field's own, a string's
    /// `…SegmentArray`, a vector's `has…` and `…Count`, a union's `…Type`, a
    /// struct's `mutable…`. A function may have a property's name – a vector
    /// of anything but scalars and a union have one alone –, but not another
    /// field's own.
    fn check_flatc_fields(&mut self, crossing: &CrossingType, fields: &[Field]) {
        let mut named = Vec::new();
        let mut properties = Vec::new();
        for field in fields {
            let subject = Subject::field(crossing, &field.name);
            let fbs = field.fbs_name();
            let own = flatc_swift_field(&fbs);
            let derived = match &field.flat {
                FlatType::String => vec![format!("{own}SegmentArray")],
                FlatType::Bytes | FlatType::Vector(_) => {
                    vec![
                        flatc_swift_field(&format!("has_{fbs}")),
                        format!("{own}Count"),
                    ]
                }
                FlatType::Union(_) => vec![flatc_swift_field(&format!("{fbs}_type"))],
                FlatType::Struct(_) => vec![flatc_swift_field(&format!("mutable_{fbs}"))],
                FlatType::Scalar(_) | FlatType::Enum(..) | FlatType::Table(_) => Vec::new(),
            };
            let function = match &field.flat {
                FlatType::Vector(element) => !matches!(**element, FlatType::Scalar(_)),
                FlatType::Union(_) => true,
                _ => false,
            };
            if !function {
                properties.push((own.clone(), subject.clone()));
            }
            properties.extend(derived.into_iter().map(|name| (name, subject.clone())));
            named.push((own, subject));
        }
        let why = |name: &str| format!("flatc's Swift reader names an accessor of both `{name}`");
        self.refused.extend(alike(named, Language::Swift, why));
        self.refused.extend(alike(properties, Language::Swift, why));
    }

    /// The layer's names of a table's fields: no two alike, none of the
    /// layer's own (`__…`).
    fn check_fields(&mut self, table: &str, fields: &[Field]) {
        let named = fields
            .iter()
            .map(|field| {
                (
                    swift_field(&field.name),
                    Subject::field_of(self.schema, table, &field.name),
                )
            })
            .collect();
        self.check_names(named);
    }

    /// The names of a type's properties or functions: no two alike, none of
    /// the layer's own (`__…`).
    fn check_names(&mut self, named: Vec<(String, Subject)>) {
        for (name, subject) in &named {
            if name.starts_with("__") {
                self.refused.push(Refusal::taken(
                    subject.clone(),
                    Language::Swift,
                    format!(
                        "its name in Swift is `{name}`, and the Swift typed layer's own names \
                         begin with `__`"
                    ),
                ));
            }
        }
        self.refused.extend(alike(named, Language::Swift, |name| {
            format!("both are named `{name}`")
        }));
    }

    /// An enum's cases, by the variants they are of: no two alike in the
    /// layer, nor in flatc's code.
    fn check_cases(&mut self, cases: &[String], flatc: &[String], of: &[Subject]) {
        for (names, by) in [(cases, ""), (flatc, " in flatc's Swift code")] {
            let named = names.iter().cloned().zip(of.iter().cloned());
            self.refused.extend(alike(named, Language::Swift, |name| {
                format!("both are named `{name}`{by}")
            }));
        }
    }

    /// A withheld type's names – each with the app's – that the members
    /// withholding its values take.
    fn check_withholding<'n>(
        &mut self,
        tipe: &str,
        names: impl Iterator<Item = (&'n Subject, &'n String)>,
    ) {
        if !self.schema.withheld.contains(tipe) {
            return;
        }
        for (subject, swift) in names {
            if WITHHOLDING.contains(&swift.as_str()) {
                self.refused.push(Refusal::taken(
                    subject.clone(),
                    Language::Swift,
                    format!(
                        "what withholds the type's values (`#[amboss::withheld]`) is named \
                         `{swift}`"
                    ),
                ));
            }
        }
    }

    /// What withholds a withheld type's values; nothing for any other.
    fn withheld(&self, tipe: &str) -> String {
        if !self.schema.withheld.contains(tipe) {
            return String::new();
        }
        let name = swift_type(tipe);
        let printed = swift_string_content(tipe);
        format!(
            "\n/// Its values are withheld: printed, dumped and mirrored it is its name.\n\
             extension {name}: Swift.CustomStringConvertible, Swift.CustomDebugStringConvertible,\n  \
             Swift.CustomReflectable\n\
             {{\n  \
             public var description: Swift.String {{ \"{printed}(withheld)\" }}\n  \
             public var debugDescription: Swift.String {{ \"{printed}(withheld)\" }}\n  \
             public var customMirror: Swift.Mirror {{ Swift.Mirror(self, children: [:]) }}\n\
             }}\n"
        )
    }

    fn enumeration(
        &mut self,
        crossing: &CrossingType,
        repr: Scalar,
        variants: &[String],
    ) -> String {
        let name = swift_type(&crossing.name);
        let cases: Vec<String> = variants.iter().map(|variant| swift_case(variant)).collect();
        let flatc: Vec<String> = variants
            .iter()
            .map(|variant| flatc_swift_case(variant))
            .collect();
        let of: Vec<Subject> = variants
            .iter()
            .map(|variant| Subject::variant(self.schema, crossing, variant))
            .collect();
        self.check_cases(&cases, &flatc, &of);
        self.check_withholding(&crossing.name, of.iter().zip(&cases));
        let mut out = format!(
            "\n{}public enum {name}: {}, Swift.Sendable, Swift.Hashable {{\n",
            doc(&crossing.origin),
            swift_scalar(repr)
        );
        for (index, case) in cases.iter().enumerate() {
            let _ = writeln!(out, "  case {case} = {index}");
        }
        out.push_str("}\n");
        out.push_str(&self.withheld(&crossing.name));
        out
    }

    fn union(&mut self, crossing: &CrossingType, members: &[UnionMember]) -> String {
        let name = swift_type(&crossing.name);
        let at = swift_string_content(&crossing.name);
        let cases: Vec<String> = members
            .iter()
            .map(|member| swift_case(&member.variant.to_string()))
            .collect();
        let flatc: Vec<String> = members
            .iter()
            .map(|member| flatc_swift_case(&member.table))
            .collect();
        let of: Vec<Subject> = members
            .iter()
            .map(|member| Subject::member(self.schema, member))
            .collect();
        self.check_cases(&cases, &flatc, &of);
        self.check_withholding(&crossing.name, of.iter().zip(&cases));
        let indirect = if self.indirect.contains(&crossing.name) {
            "indirect "
        } else {
            ""
        };
        let mut declared = String::new();
        let mut read = String::new();
        for ((index, member), case) in members.iter().enumerate().zip(&cases) {
            let fields = self.member_fields(&member.table);
            self.check_fields(&member.table, fields);
            if fields.is_empty() {
                let _ = writeln!(declared, "  case {case}");
                let _ = write!(
                    read,
                    "    case {}:\n      \
                     _ = try _present(__u, __at)\n      \
                     return {name}.{case}\n",
                    index + 1
                );
                continue;
            }
            let mut items = Vec::new();
            let mut values = Vec::new();
            let mut throws = false;
            for field in fields {
                let tipe = self.typed(&field.mapped);
                let mut vars = 0;
                let value = self.read(
                    &field.mapped,
                    field,
                    "__t",
                    &format!("{}.{}", member.table, field.name),
                    &mut vars,
                    false,
                );
                throws |= value.throws;
                match labelled(field) {
                    Some(label) => {
                        items.push(format!("{label}: {tipe}"));
                        values.push(format!("{}: {}", swift_label(&field.name), value.code));
                    }
                    None => {
                        items.push(tipe);
                        values.push(value.code);
                    }
                }
            }
            let _ = writeln!(declared, "  case {case}({})", items.join(", "));
            let built = Expr {
                code: format!("{name}.{case}({})", values.join(", ")),
                throws,
            };
            let _ = write!(
                read,
                "    case {}:\n      \
                 let __t = try _present(__u, __at)\n      \
                 return {}\n",
                index + 1,
                built.tried()
            );
        }
        format!(
            "\n{}public {indirect}enum {name}: Swift.Sendable, Swift.Hashable {{\n\
             {declared}\n  \
             /// The member `__tag` names, its table `__u`; `nil` for none.\n  \
             fileprivate static func _read(\n    \
             _ __tag: Swift.UInt8, _ __u: _Table?, _ __at: Swift.String\n  \
             ) throws -> {name}? {{\n    \
             switch __tag {{\n    \
             case 0:\n      \
             return nil\n\
             {read}    \
             default:\n      \
             throw AmbossReadError.unknown(at: \"{at}\", value: Swift.Int(__tag))\n    \
             }}\n  \
             }}\n\
             }}\n{}",
            doc(&crossing.origin),
            self.withheld(&crossing.name)
        )
    }

    fn table(&mut self, crossing: &CrossingType, fields: &[Field]) -> String {
        let name = swift_type(&crossing.name);
        self.check_fields(&crossing.name, fields);
        let properties: Vec<String> = fields
            .iter()
            .map(|field| swift_field(&field.name))
            .collect();
        let of: Vec<Subject> = fields
            .iter()
            .map(|field| Subject::field(crossing, &field.name))
            .collect();
        self.check_withholding(&crossing.name, of.iter().zip(&properties));
        let line = if crossing.name == UNIT {
            "/// Rust's `()`.\n".to_string()
        } else if self.tuples.contains(crossing.name.as_str()) {
            "/// A Rust tuple, its items `field0`, `field1`, ….\n".to_string()
        } else {
            doc(&crossing.origin)
        };
        let mut out = format!("\n{line}public struct {name}: Swift.Sendable, Swift.Hashable {{\n");
        let mut parameters = Vec::new();
        let mut assigned = String::new();
        let mut read = String::new();
        for field in fields {
            let property = swift_field(&field.name);
            let tipe = self.typed(&field.mapped);
            let _ = writeln!(out, "  public let {property}: {tipe}");
            parameters.push(if field.mapped.is_optional() {
                format!("{property}: {tipe} = nil")
            } else {
                format!("{property}: {tipe}")
            });
            let _ = writeln!(assigned, "    self.{property} = {property}");
            let mut vars = 0;
            let value = self.read(
                &field.mapped,
                field,
                "__t",
                &format!("{}.{}", crossing.name, field.name),
                &mut vars,
                false,
            );
            let _ = writeln!(read, "    self.{property} = {}", value.tried());
        }
        if !fields.is_empty() {
            out.push('\n');
        }
        let _ = write!(
            out,
            "  public init({}) {{\n{assigned}  }}\n\n  \
             /// The `{}` a buffer is rooted in, once flatc's verifier checked it.\n  \
             public init(_ buffer: FlatBuffers.ByteBuffer) throws {{\n    \
             try self.init(_read: _root(buffer, {}.self))\n  \
             }}\n\n  \
             /// The `{}` the bytes are rooted in.\n  \
             public init(_ bytes: [Swift.UInt8]) throws {{\n    \
             try self.init(FlatBuffers.ByteBuffer(bytes: bytes))\n  \
             }}\n\n  \
             fileprivate init(_read __t: _Table) throws {{\n{read}  }}\n\
             }}\n{}",
            parameters.join(", "),
            crossing.name,
            flatc_swift_type(&crossing.name),
            crossing.name,
            self.withheld(&crossing.name)
        );
        out
    }

    /// A struct: a value type of its fields, read at its position in the
    /// verified buffer – each field at its offset.
    fn structure(&mut self, crossing: &CrossingType, layout: &StructLayout) -> String {
        let name = swift_type(&crossing.name);
        let properties: Vec<String> = layout
            .fields
            .iter()
            .map(|field| swift_field(&field.name))
            .collect();
        let of: Vec<Subject> = layout
            .fields
            .iter()
            .map(|field| Subject::field(crossing, &field.name))
            .collect();
        self.check_names(properties.iter().cloned().zip(of.iter().cloned()).collect());
        self.check_withholding(&crossing.name, of.iter().zip(&properties));
        let accessors = layout.fields.iter().zip(&of).flat_map(|(field, of)| {
            let parts = field.parts().into_iter();
            parts.map(move |(part, _)| (flatc_swift_field(&part), of.clone()))
        });
        self.refused
            .extend(alike(accessors, Language::Swift, |name| {
                format!("flatc's Swift struct names an accessor of both `{name}`")
            }));
        let mut out = format!(
            "\n{}public struct {name}: Swift.Sendable, Swift.Hashable {{\n",
            doc(&crossing.origin)
        );
        let mut parameters = Vec::new();
        let mut checks = Vec::new();
        let mut assigned = String::new();
        let mut read = String::new();
        for (field, property) in layout.fields.iter().zip(&properties) {
            let tipe = self.typed(&field.mapped);
            let _ = writeln!(out, "  public let {property}: {tipe}");
            parameters.push(format!("{property}: {tipe}"));
            length_checks(
                &field.mapped,
                property,
                &format!("{}.{}", crossing.name, field.name),
                &mut checks,
            );
            let _ = writeln!(assigned, "    self.{property} = {property}");
            let value = self.inline(
                &field.mapped,
                field.offset,
                field.element_size,
                &format!("{}.{}", crossing.name, field.name),
            );
            let _ = writeln!(read, "    self.{property} = {}", value.tried());
        }
        let made = if checks.is_empty() {
            format!("\n  public init({}) {{\n", parameters.join(", "))
        } else {
            self.length_checked = true;
            format!(
                "\n  /// Throws `{VALUE_ERROR}.wrongLength` for an array of another length\n  \
                 /// than its own: flatc's struct holds exactly that many, inline.\n  \
                 public init({}) throws {{\n{}",
                parameters.join(", "),
                checks.concat()
            )
        };
        let _ = write!(
            out,
            "{made}{assigned}  }}\n\n  \
             /// The struct at `__p` of the buffer `__t` lies in, once flatc's verifier\n  \
             /// checked it.\n  \
             fileprivate init(_read __t: _Table, at __p: Swift.Int32) throws {{\n{read}  }}\n\
             }}\n{}",
            self.withheld(&crossing.name)
        );
        out
    }

    /// The expression reading a struct's value of the mapping at the
    /// offset `offset` of the struct at `__p`, one element `size` bytes.
    fn inline(&mut self, mapped: &Mapped, offset: usize, size: usize, at: &str) -> Expr {
        let position = if offset == 0 {
            "__p".to_string()
        } else {
            format!("__p &+ {offset}")
        };
        match mapped {
            Mapped::Scalar {
                scalar: Scalar::Bool,
                ..
            } => Expr::plain(format!("__t.at({position}, Swift.UInt8.self) != 0")),
            Mapped::Scalar { scalar, .. } => Expr::plain(format!(
                "__t.at({position}, {}.self)",
                swift_scalar(*scalar)
            )),
            Mapped::Enum { ident, repr } => Expr::throwing(format!(
                "_known({}.self, __t.at({position}, {}.self), \"{}\")",
                swift_type(&ident.to_string()),
                swift_scalar(*repr),
                swift_string_content(at)
            )),
            Mapped::Struct { ident } => Expr::throwing(format!(
                "{}(_read: __t, at: {position})",
                swift_type(&ident.to_string())
            )),
            Mapped::Newtype { ident, inner } => {
                let inner = self.inline(inner, offset, size, at);
                Expr {
                    code: format!(
                        "{}(rawValue: {})",
                        swift_type(&ident.to_string()),
                        inner.code
                    ),
                    throws: inner.throws,
                }
            }
            Mapped::Bytes(Seq::Array { len: Some(len) }) => {
                let items: Vec<String> = (0..*len)
                    .map(|index| {
                        let at = offset + index;
                        if at == 0 {
                            "__t.at(__p, Swift.UInt8.self)".to_string()
                        } else {
                            format!("__t.at(__p &+ {at}, Swift.UInt8.self)")
                        }
                    })
                    .collect();
                Expr::plain(format!("[{}]", items.join(", ")))
            }
            Mapped::Seq {
                seq: Seq::Array { len: Some(len) },
                inner,
                entry: None,
            } => {
                let items: Vec<Expr> = (0..*len)
                    .map(|index| self.inline(inner, offset + index * size, size, at))
                    .collect();
                Expr {
                    code: format!(
                        "[{}]",
                        items
                            .iter()
                            .map(|item| item.code.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    throws: items.iter().any(|item| item.throws),
                }
            }
            _ => self.unreadable(at, "a value of no fixed size in a struct"),
        }
    }

    /// The bytes the schema's struct `name` takes.
    fn struct_size(&mut self, name: &str) -> usize {
        match self.schema.get(name).map(|crossing| &crossing.shape) {
            Some(Shape::Struct(layout)) => layout.size,
            _ => {
                self.problems.push(format!(
                    "the schema holds no struct `{name}` the Swift typed layer reads"
                ));
                0
            }
        }
    }

    /// The fields of a union member's table.
    fn member_fields(&mut self, table: &str) -> &'a [Field] {
        match self.schema.get(table).map(|crossing| &crossing.shape) {
            Some(Shape::Table(fields)) => fields,
            _ => {
                self.problems.push(format!(
                    "the schema holds no table `{table}` the Swift typed layer reads"
                ));
                &[]
            }
        }
    }

    /// The field `name` of the helper table `table`, which a value is read
    /// through.
    fn helper_field(&mut self, table: &str, name: &str) -> Option<&'a Field> {
        let found = match self.schema.get(table).map(|crossing| &crossing.shape) {
            Some(Shape::Table(fields)) => fields.iter().find(|field| field.name == name),
            _ => None,
        };
        if found.is_none() {
            self.problems.push(format!(
                "the schema holds no field `{table}.{name}` the Swift typed layer reads"
            ));
        }
        found
    }

    /// The Swift type a value of the mapping is.
    fn typed(&mut self, mapped: &Mapped) -> String {
        match mapped {
            Mapped::Scalar { scalar, .. } => swift_scalar(*scalar).to_string(),
            Mapped::Enum { ident, .. }
            | Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
            | Mapped::Worded { phrase: ident, .. } => swift_type(&ident.to_string()),
            Mapped::Text(_) => "Swift.String".to_string(),
            Mapped::Bytes(_) | Mapped::Uuid => "[Swift.UInt8]".to_string(),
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
                swift_type(&name)
            }
            Mapped::Unit => swift_type(UNIT),
            Mapped::Option { inner, .. } => format!("{}?", self.typed(inner)),
            Mapped::Seq { seq, inner, .. } => {
                let element = self.typed(inner);
                match seq {
                    Seq::HashSet | Seq::BTreeSet => format!("Swift.Set<{element}>"),
                    _ => format!("[{element}]"),
                }
            }
            Mapped::Map { key, value, .. } => {
                format!("[{}: {}]", self.typed(key), self.typed(value))
            }
            Mapped::Tuple { name, .. } => swift_type(name),
            Mapped::Indirect { inner, .. } => self.typed(inner),
            Mapped::Absent => "Swift.Never".to_string(),
        }
    }

    /// The expression reading a value of the mapping at `slot` of the
    /// table `owner` (a `_Table`): of the type [`Layer::typed`] names, a
    /// reference the buffer lacks thrown as missing – but where
    /// `optional`, an `Option`'s inner value, which is `nil` then.
    fn read(
        &mut self,
        mapped: &Mapped,
        slot: &Field,
        owner: &str,
        at: &str,
        vars: &mut usize,
        optional: bool,
    ) -> Expr {
        let voffset = slot.voffset();
        let quoted = swift_string_content(at);
        let required = |value: Expr| -> Expr {
            if optional {
                value
            } else {
                Expr::throwing(format!("_present({}, \"{quoted}\")", value.code))
            }
        };
        match mapped {
            Mapped::Scalar {
                scalar: Scalar::Bool,
                ..
            } => Expr::plain(format!("{owner}.scalar({voffset}, Swift.UInt8(0)) != 0")),
            Mapped::Scalar { scalar, .. } => {
                let tipe = swift_scalar(*scalar);
                Expr::plain(format!("{owner}.scalar({voffset}, {tipe}(0))"))
            }
            Mapped::Enum { ident, repr } => Expr::throwing(format!(
                "_known({}.self, {owner}.scalar({voffset}, {}(0)), \"{quoted}\")",
                swift_type(&ident.to_string()),
                swift_scalar(*repr)
            )),
            Mapped::Newtype { ident, inner } => {
                let name = swift_type(&ident.to_string());
                let value = self.read(inner, slot, owner, at, vars, optional);
                if optional {
                    let var = next_var("__v", vars);
                    let tipe = self.typed(inner);
                    Expr {
                        code: format!(
                            "({}).map({{ ({var}: {tipe}) -> {name} in {name}(rawValue: {var}) }})",
                            value.code
                        ),
                        throws: value.throws,
                    }
                } else {
                    Expr {
                        code: format!("{name}(rawValue: {})", value.code),
                        throws: value.throws,
                    }
                }
            }
            Mapped::Indirect { inner, .. } => self.read(inner, slot, owner, at, vars, optional),
            Mapped::Option {
                inner,
                wrapper: Some(wrapper),
            } => {
                let Some(content) = self.helper_field(wrapper, "value") else {
                    return self.unreadable(at, "an `Option` without its wrapper");
                };
                let var = next_var("__w", vars);
                let tipe = self.typed(inner);
                let value = self.read(inner, content, &var, at, vars, false);
                Expr {
                    code: format!(
                        "{owner}.table({voffset}).map({{ ({var}: _Table) -> {tipe} in {} }})",
                        value.tried()
                    ),
                    throws: value.throws,
                }
            }
            Mapped::Option {
                inner,
                wrapper: None,
            } => self.read(inner, slot, owner, at, vars, true),
            Mapped::Text(_) => required(Expr::throwing(format!(
                "{owner}.string({voffset}, \"{quoted}\")"
            ))),
            Mapped::Bytes(_) | Mapped::Uuid => required(Expr::plain(format!(
                "{owner}.scalars({voffset}, Swift.UInt8.self)"
            ))),
            Mapped::Table { ident } => {
                self.read_table(&ident.to_string(), owner, voffset, at, vars, optional)
            }
            Mapped::Tuple { name, .. } => self.read_table(name, owner, voffset, at, vars, optional),
            Mapped::Unit => self.read_table(UNIT, owner, voffset, at, vars, optional),
            Mapped::Struct { ident } => {
                let name = swift_type(&ident.to_string());
                if optional {
                    let var = next_var("__x", vars);
                    Expr::throwing(format!(
                        "{owner}.structure({voffset}).map({{ ({var}: Swift.Int32) -> {name} in \
                         try {name}(_read: {owner}, at: {var}) }})"
                    ))
                } else {
                    Expr::throwing(format!(
                        "{name}(_read: {owner}, at: _present({owner}.structure({voffset}), \"{quoted}\"))"
                    ))
                }
            }
            Mapped::Union { ident } | Mapped::Worded { phrase: ident, .. } => {
                required(Expr::throwing(format!(
                    "{}._read({owner}.scalar({}, Swift.UInt8(0)), {owner}.table({voffset}), \"{quoted}\")",
                    swift_type(&ident.to_string()),
                    slot.type_voffset()
                )))
            }
            Mapped::Seq { seq, inner, entry } => {
                let element = self.typed(inner);
                let list = self.read_list(inner, entry.as_deref(), owner, voffset, at, vars);
                match seq {
                    Seq::HashSet | Seq::BTreeSet if optional => {
                        let var = next_var("__l", vars);
                        Expr {
                            code: format!(
                                "({}).map({{ ({var}: [{element}]) -> Swift.Set<{element}> in \
                                 Swift.Set({var}) }})",
                                list.code
                            ),
                            throws: list.throws,
                        }
                    }
                    Seq::HashSet | Seq::BTreeSet => Expr::throwing(format!(
                        "Swift.Set<{element}>(_present({}, \"{quoted}\"))",
                        list.code
                    )),
                    _ => required(list),
                }
            }
            Mapped::Map {
                key, value, entry, ..
            } => {
                let (Some(key_field), Some(value_field)) = (
                    self.helper_field(entry, "key"),
                    self.helper_field(entry, "value"),
                ) else {
                    return self.unreadable(at, "a map without its entry");
                };
                let var = next_var("__e", vars);
                let key_type = self.typed(key);
                let value_type = self.typed(value);
                let key = self.read(key, key_field, &var, &format!("{at}.key"), vars, false);
                let value = self.read(
                    value,
                    value_field,
                    &var,
                    &format!("{at}.value"),
                    vars,
                    false,
                );
                let pair = Expr {
                    code: format!("({}, {})", key.code, value.code),
                    throws: key.throws || value.throws,
                };
                let entries = format!(
                    "{owner}.tables({voffset}, {{ ({var}: _Table) -> ({key_type}, {value_type}) in {} }})",
                    pair.tried()
                );
                let unique = "uniquingKeysWith: { _, __last in __last }";
                if optional {
                    let list = next_var("__l", vars);
                    Expr {
                        code: format!(
                            "({entries}).map({{ ({list}: [({key_type}, {value_type})]) -> \
                             [{key_type}: {value_type}] in Swift.Dictionary({list}, {unique}) }})"
                        ),
                        throws: pair.throws,
                    }
                } else {
                    Expr::throwing(format!(
                        "Swift.Dictionary(_present({entries}, \"{quoted}\"), {unique})"
                    ))
                }
            }
            Mapped::Absent => self.unreadable(at, "a type without values"),
        }
    }

    /// A table's struct read from the table at `voffset`.
    fn read_table(
        &mut self,
        table: &str,
        owner: &str,
        voffset: u16,
        at: &str,
        vars: &mut usize,
        optional: bool,
    ) -> Expr {
        let name = swift_type(table);
        if optional {
            let var = next_var("__x", vars);
            Expr::throwing(format!(
                "{owner}.table({voffset}).map({{ ({var}: _Table) -> {name} in try {name}(_read: {var}) }})"
            ))
        } else {
            Expr::throwing(format!(
                "{name}(_read: _present({owner}.table({voffset}), \"{}\"))",
                swift_string_content(at)
            ))
        }
    }

    /// The elements of the vector at `voffset` as an `[E]?`: an entry's
    /// value each, or the elements themselves – scalars, strings, tables.
    fn read_list(
        &mut self,
        inner: &Mapped,
        entry: Option<&str>,
        owner: &str,
        voffset: u16,
        at: &str,
        vars: &mut usize,
    ) -> Expr {
        let element = self.typed(inner);
        let at = format!("{at}[]");
        if let Some(entry) = entry {
            let Some(content) = self.helper_field(entry, "value") else {
                return self.unreadable(&at, "a vector without its entry");
            };
            let var = next_var("__e", vars);
            let value = self.read(inner, content, &var, &at, vars, false);
            return Expr {
                code: format!(
                    "{owner}.tables({voffset}, {{ ({var}: _Table) -> {element} in {} }})",
                    value.tried()
                ),
                throws: value.throws,
            };
        }
        let quoted = swift_string_content(&at);
        let (fetched, raw) = match base(inner) {
            Mapped::Scalar { scalar, .. } => {
                let raw = match scalar {
                    Scalar::Bool => "Swift.UInt8",
                    scalar => swift_scalar(*scalar),
                };
                (
                    Expr::plain(format!("{owner}.scalars({voffset}, {raw}.self)")),
                    raw,
                )
            }
            Mapped::Enum { repr, .. } => {
                let raw = swift_scalar(*repr);
                (
                    Expr::plain(format!("{owner}.scalars({voffset}, {raw}.self)")),
                    raw,
                )
            }
            Mapped::Text(_) => (
                Expr::throwing(format!("{owner}.strings({voffset}, \"{quoted}\")")),
                "Swift.String",
            ),
            Mapped::Table { .. } | Mapped::Tuple { .. } | Mapped::Unit => {
                let var = next_var("__e", vars);
                let value = self.convert(inner, &var, &at);
                return Expr {
                    code: format!(
                        "{owner}.tables({voffset}, {{ ({var}: _Table) -> {element} in {} }})",
                        value.tried()
                    ),
                    throws: value.throws,
                };
            }
            Mapped::Struct { ident } => {
                let size = self.struct_size(&ident.to_string());
                let var = next_var("__e", vars);
                let value = self.convert(inner, &format!("{owner}, at: {var}"), &at);
                return Expr {
                    code: format!(
                        "{owner}.structs({voffset}, {size}, {{ ({var}: Swift.Int32) -> {element} in {} }})",
                        value.tried()
                    ),
                    throws: value.throws,
                };
            }
            _ => return self.unreadable(&at, "an element no vector holds"),
        };
        let var = next_var("__x", vars);
        let value = self.convert(inner, &var, &at);
        if value.code == var {
            return fetched;
        }
        Expr {
            code: format!(
                "{}?.map({{ ({var}: {raw}) -> {element} in {} }})",
                fetched.code,
                value.tried()
            ),
            throws: fetched.throws || value.throws,
        }
    }

    /// The expression converting `value` – a vector's element in hand, of
    /// its schema type (a `_Table` for a table) – to the layer's type.
    fn convert(&mut self, mapped: &Mapped, value: &str, at: &str) -> Expr {
        match mapped {
            Mapped::Scalar {
                scalar: Scalar::Bool,
                ..
            } => Expr::plain(format!("{value} != 0")),
            Mapped::Scalar { .. } | Mapped::Text(_) => Expr::plain(value.to_string()),
            Mapped::Enum { ident, .. } => Expr::throwing(format!(
                "_known({}.self, {value}, \"{}\")",
                swift_type(&ident.to_string()),
                swift_string_content(at)
            )),
            // A struct's `value` is its table and its position:
            // `__t, at: __e`.
            Mapped::Table { ident } | Mapped::Struct { ident } => Expr::throwing(format!(
                "{}(_read: {value})",
                swift_type(&ident.to_string())
            )),
            Mapped::Tuple { name, .. } => {
                Expr::throwing(format!("{}(_read: {value})", swift_type(name)))
            }
            Mapped::Unit => Expr::throwing(format!("{}(_read: {value})", swift_type(UNIT))),
            Mapped::Newtype { ident, inner } => {
                let inner = self.convert(inner, value, at);
                Expr {
                    code: format!(
                        "{}(rawValue: {})",
                        swift_type(&ident.to_string()),
                        inner.code
                    ),
                    throws: inner.throws,
                }
            }
            Mapped::Indirect { inner, .. } => self.convert(inner, value, at),
            _ => self.unreadable(at, "an element no vector holds"),
        }
    }

    /// A value the schema never holds where the layer found it – a problem,
    /// the mapping and the layer disagreeing.
    fn unreadable(&mut self, at: &str, what: &str) -> Expr {
        self.problems.push(format!(
            "`{at}`: the Swift typed layer cannot read {what} here"
        ));
        Expr::plain("Swift.fatalError()".to_string())
    }
}

/// The guards of a struct's `init` for the arrays a field of the mapping
/// at `place` holds – its own, a newtype's, each element's –, one per
/// array, before any is read by its index.
fn length_checks(mapped: &Mapped, place: &str, at: &str, checks: &mut Vec<String>) {
    let guard = |len: usize| {
        format!(
            "    guard {place}.count == {len} else {{\n      \
             throw {VALUE_ERROR}.wrongLength(at: \"{}\", expected: {len}, found: {place}.count)\n    \
             }}\n",
            swift_string_content(at)
        )
    };
    match mapped {
        Mapped::Newtype { inner, .. } => {
            length_checks(inner, &format!("{place}.rawValue"), at, checks);
        }
        Mapped::Bytes(Seq::Array { len: Some(len) }) => checks.push(guard(*len)),
        Mapped::Seq {
            seq: Seq::Array { len: Some(len) },
            inner,
            entry: None,
        } => {
            checks.push(guard(*len));
            for index in 0..*len {
                length_checks(inner, &format!("{place}[{index}]"), at, checks);
            }
        }
        _ => {}
    }
}

/// The label of a field as an enum case's associated value: none for a
/// tuple variant's.
fn labelled(field: &Field) -> Option<String> {
    match field.member {
        Some(syn::Member::Unnamed(_)) => None,
        _ => Some(swift_field(&field.name)),
    }
}

/// The mapping a vector's element is read as: its newtypes and pointers
/// seen through.
fn base(mapped: &Mapped) -> &Mapped {
    match mapped {
        Mapped::Newtype { inner, .. } | Mapped::Indirect { inner, .. } => base(inner),
        _ => mapped,
    }
}

/// The tuples' tables and `Unit` a value of the mapping is read through.
fn tuples_of<'m>(mapped: &'m Mapped, tuples: &mut BTreeSet<&'m str>) {
    match mapped {
        Mapped::Tuple { name, items } => {
            tuples.insert(name);
            for item in items {
                tuples_of(item, tuples);
            }
        }
        Mapped::Unit => {
            tuples.insert(UNIT);
        }
        Mapped::Option { inner, .. }
        | Mapped::Seq { inner, .. }
        | Mapped::Newtype { inner, .. }
        | Mapped::Indirect { inner, .. } => tuples_of(inner, tuples),
        Mapped::Map { key, value, .. } => {
            tuples_of(key, tuples);
            tuples_of(value, tuples);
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
        | Mapped::Absent => {}
    }
}

/// The Swift value types a value of the mapping holds inline – a struct,
/// a union's enum, a newtype, a tuple –, each newtype's own recorded in
/// `holds`; a vector, a set and a map hold theirs on the heap.
fn held_by_value(
    mapped: &Mapped,
    held: &mut BTreeSet<String>,
    holds: &mut BTreeMap<String, BTreeSet<String>>,
) {
    match mapped {
        Mapped::Table { ident }
        | Mapped::Struct { ident }
        | Mapped::Union { ident }
        | Mapped::Worded { phrase: ident, .. } => {
            held.insert(ident.to_string());
        }
        Mapped::Tuple { name, items } => {
            held.insert(name.clone());
            let mut own = BTreeSet::new();
            for item in items {
                held_by_value(item, &mut own, holds);
            }
            holds.entry(name.clone()).or_default().extend(own);
        }
        Mapped::Newtype { ident, inner } => {
            held.insert(ident.to_string());
            let mut own = BTreeSet::new();
            held_by_value(inner, &mut own, holds);
            holds.entry(ident.to_string()).or_default().extend(own);
        }
        Mapped::Indirect { inner, .. } | Mapped::Option { inner, .. } => {
            held_by_value(inner, held, holds);
        }
        Mapped::Scalar { .. }
        | Mapped::Enum { .. }
        | Mapped::Text(_)
        | Mapped::Bytes(_)
        | Mapped::Uuid
        | Mapped::Unit
        | Mapped::Seq { .. }
        | Mapped::Map { .. }
        | Mapped::Absent => {}
    }
}

/// Whether `to` is held, by value, by what `from` holds – through no type
/// of `avoiding`.
fn reaches(
    holds: &BTreeMap<String, BTreeSet<String>>,
    from: &str,
    to: &str,
    avoiding: &BTreeSet<String>,
) -> bool {
    let mut seen = BTreeSet::new();
    let mut queue: Vec<&str> = holds
        .get(from)
        .map(|held| held.iter().map(String::as_str).collect())
        .unwrap_or_default();
    while let Some(next) = queue.pop() {
        if next == to {
            return true;
        }
        if avoiding.contains(next) || !seen.insert(next) {
            continue;
        }
        if let Some(held) = holds.get(next) {
            queue.extend(held.iter().map(String::as_str));
        }
    }
    false
}

fn swift_scalar(scalar: Scalar) -> &'static str {
    match scalar {
        Scalar::Bool => "Swift.Bool",
        Scalar::U8 => "Swift.UInt8",
        Scalar::I8 => "Swift.Int8",
        Scalar::U16 => "Swift.UInt16",
        Scalar::I16 => "Swift.Int16",
        Scalar::U32 => "Swift.UInt32",
        Scalar::I32 => "Swift.Int32",
        Scalar::U64 => "Swift.UInt64",
        Scalar::I64 => "Swift.Int64",
        Scalar::F32 => "Swift.Float",
        Scalar::F64 => "Swift.Double",
    }
}

/// Text inside a Swift string literal: `\` and `"` escaped.
fn swift_string_content(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Where the app's codegen step writes: the schema's `.fbs`, which
/// `flatc --swift -o <swift>` compiles into [`flatc_swift_file`], and the
/// typed layer beside it, `<swift>/<stem>.swift`.
#[derive(Debug, Clone, Copy)]
pub struct SwiftFiles<'p> {
    pub fbs: &'p Path,
    pub swift: &'p Path,
}

/// Writes the schema's `.fbs` and its Swift typed layer, each unless it
/// holds that content already – an unchanged schema leaves the build
/// tools' timestamps alone. Returns the typed layer's path; `flatc
/// --swift` writes its code beside it.
///
/// # Errors
/// What [`emit_swift`] refuses, a `.fbs` path without a file name, a file
/// that cannot be written.
pub fn write_swift(schema: &Schema, files: &SwiftFiles) -> Result<PathBuf, WriteError> {
    let stem = stem(files.fbs)?;
    let layer = emit_swift(schema, &flatc_swift_file(stem)).map_err(WriteError::Schema)?;
    let typed = files.swift.join(format!("{stem}.swift"));
    write(files.fbs, &emit_fbs(&schema.types))?;
    write(&typed, &layer)?;
    Ok(typed)
}
