//! The schema of a fixture's types: a test per Rust shape, reachability,
//! determinism, and `flatc` compiling what is emitted; the Dart and the
//! Swift typed layers over flatc's code, the Kotlin one over its own
//! checked reader, and the Rust one over Amboss's.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

use amboss_schema::{
    AnswerRoot, CallRoot, CrossingType, DartFiles, Field, FlatType, KotlinFiles, Mapped,
    ModelRoots, Origin, PHRASE_UNION, Roots, RustFiles, Scalar, Schema, SchemaError, Shape,
    ShellFnRoot, SwiftFiles, TypeRegistry, UnionMember, ViewRoot, Width, emit_dart, emit_fbs,
    emit_kotlin, emit_rust, emit_swift, open_items, reachable, write_dart, write_kotlin,
    write_rust, write_swift,
};
use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
use pretty_assertions::assert_eq;
use syn::parse_quote;

/// Every shape the mapping knows, as an app's types hold them.
const EVERY_SHAPE: &str = r#"
    pub struct Shelf<'a> {
        pub title: &'a str,
        pub owner: String,
        pub count: u32,
        pub big: u64,
        pub signed: i64,
        pub index: usize,
        pub ratio: f64,
        pub open: bool,
        pub key: RootKey,
        pub serial: Serial,
        pub kind: Kind,
        pub cover: Cover,
        pub maybe_count: Option<u32>,
        pub maybe_kind: Option<Kind>,
        pub maybe_note: Option<String>,
        pub maybe_cover: Option<Cover>,
        pub books: Vec<Book>,
        pub covers: Vec<Cover>,
        pub tags: Vec<String>,
        pub counts: Vec<u32>,
        pub kinds: Vec<Kind>,
        pub rows: Vec<Vec<u32>>,
        pub notes: Vec<Option<String>>,
        pub bytes: Vec<u8>,
        pub hash: [u8; 32],
        pub borrowed_bytes: &'a [u8],
        pub id: Uuid,
        pub by_key: HashMap<RootKey, u32>,
        pub by_cover: HashMap<Cover, Vec<Book>>,
        pub keys: HashSet<RootKey>,
        pub ordered: BTreeMap<u32, String>,
        pub pair: (RootKey, Book),
        pub boxed: Box<Book>,
        pub never: Never,
        pub unit_part: Marker,
        pub point: Point,
        pub dots: Vec<Dot>,
        pub maybe_dot: Option<Dot>,
        pub anchor: Anchor,
        pub maybe_dots: Vec<Option<Dot>>,
        pub sides: Sides,
    }

    pub struct Book { pub title: String }
    pub struct RootKey(pub PublicKey);
    pub struct PublicKey([u8; 33]);
    pub struct Serial(pub u32);
    pub struct Point(pub i32, pub i32);
    pub struct Dot { pub x: f32, pub y: f32, pub pressure: f32, pub tool: Tool, pub tilt: [u16; 2] }
    pub struct Anchor { pub at: Dot, pub weight: Weight, pub pinned: bool, pub ends: [Dot; 2] }
    pub struct Weight(pub f64);
    pub struct Marker;

    /// Names flatc's code of a shell does not compile with, which the
    /// `.fbs` renames: unions named as keywords flatc's Swift or Dart
    /// escapes, a field flatc's Dart names `fb`, as a member of `Object` or
    /// private – on a table and on a struct.
    pub struct Sides {
        pub left: Cover,
        pub right: Cover,
        pub on: Cover,
        pub r#in: Cover,
        pub fb: Cover,
        pub to_string: u32,
        pub _hidden: u32,
        pub grip: Grip,
    }
    pub struct Grip { pub fb: u8, pub hash_code: u16, pub _hidden: [u8; 2] }
    pub struct Wrapped(pub Book);

    pub enum Kind { Novel, Poem }
    pub enum Tool { Pen, Brush }

    pub enum Cover {
        Plain,
        Printed(String),
        Painted { by: String, year: u16 },
        Impossible(Never),
    }

    pub enum Never {}

    pub struct Opening { pub path: String, pub kind: Kind, pub cover: Option<Cover> }

    pub struct Constants { pub palette: Vec<Swatch>, pub margin: u32, pub title: String }
    pub struct Swatch { pub red: u8, pub green: u8, pub blue: u8 }

    pub struct Unreached { pub left: u32 }
"#;

fn registry(source: &str) -> TypeRegistry {
    let file = ParsedFile {
        base_path: parse_quote!(crate::fixture),
        source_code: SourceCodeString(source.to_string()),
    };
    TypeRegistry::build([&file]).expect("the fixture parses")
}

fn view(name: &str, returns: syn::Type) -> Roots {
    Roots {
        views: vec![view_root(name, returns)],
        ..Roots::default()
    }
}

/// A view without parameters.
fn view_root(name: &str, returns: syn::Type) -> ViewRoot {
    ViewRoot {
        name: syn::Ident::new(name, proc_macro2::Span::call_site()),
        params: Vec::new(),
        returns: Some(returns),
    }
}

fn schema(source: &str, roots: &Roots) -> Schema {
    reachable(&registry(source), &[], roots).expect("the fixture maps")
}

fn refused(source: &str, roots: &Roots) -> SchemaError {
    reachable(&registry(source), &[], roots).expect_err("the fixture is refused")
}

/// What the app is told of the names refused, beside no other problem.
fn refused_names(source: &str, roots: &Roots) -> Vec<String> {
    let error = refused(source, roots);
    assert_eq!(error.problems, Vec::<String>::new());
    error.names
}

/// What the app is told of a refused name: in which languages and where, and
/// why, a line each.
fn told(name: &str, said: &str, what: &str, why: &[&str]) -> String {
    format!(
        "the name `{name}` {said} and has to change: {what}\n  {}",
        why.join("\n  ")
    )
}

/// The fields of a table: each name with its schema type and its slot.
fn fields(schema: &Schema, table: &str) -> Vec<(String, String, u16)> {
    match &schema
        .get(table)
        .unwrap_or_else(|| panic!("`{table}` is in the schema"))
        .shape
    {
        Shape::Table(fields) => fields
            .iter()
            .map(|field| (field.name.clone(), field.flat.fbs(), field.slot))
            .collect(),
        shape => panic!("`{table}` is no table: {shape:?}"),
    }
}

/// The fields of a struct as its `.fbs` declares them – an array's elements
/// each a field – with their schema types and offsets; its size and its
/// alignment.
fn struct_fields(schema: &Schema, name: &str) -> (Vec<(String, String, usize)>, usize, usize) {
    match &schema
        .get(name)
        .unwrap_or_else(|| panic!("`{name}` is in the schema"))
        .shape
    {
        Shape::Struct(layout) => (
            layout
                .fields
                .iter()
                .flat_map(|field| {
                    field
                        .parts()
                        .into_iter()
                        .map(|(part, offset)| (part, field.element.fbs(), offset))
                })
                .collect(),
            layout.size,
            layout.align,
        ),
        shape => panic!("`{name}` is no struct: {shape:?}"),
    }
}

fn part_list(parts: &[(&str, &str, usize)]) -> Vec<(String, String, usize)> {
    parts
        .iter()
        .map(|(name, flat, offset)| (name.to_string(), flat.to_string(), *offset))
        .collect()
}

fn field_list(fields: &[(&str, &str, u16)]) -> Vec<(String, String, u16)> {
    fields
        .iter()
        .map(|(name, flat, slot)| (name.to_string(), flat.to_string(), *slot))
        .collect()
}

fn every_shape() -> Schema {
    schema(EVERY_SHAPE, &view("shelf", parse_quote!(Shelf<'a>)))
}

// Scenario: a struct with named fields. It is a table of its fields in
// declaration order, a slot each – a union two, its type and its value
// (voffset 4 + 2·slot) –, a field holding an empty enum left out.
#[test]
fn a_struct_is_a_table_of_its_fields_in_order() {
    let schema = every_shape();
    let shelf = fields(&schema, "Shelf");
    let names: Vec<&str> = shelf.iter().map(|(name, _, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "title",
            "owner",
            "count",
            "big",
            "signed",
            "index",
            "ratio",
            "open",
            "key",
            "serial",
            "kind",
            "cover",
            "maybe_count",
            "maybe_kind",
            "maybe_note",
            "maybe_cover",
            "books",
            "covers",
            "tags",
            "counts",
            "kinds",
            "rows",
            "notes",
            "bytes",
            "hash",
            "borrowed_bytes",
            "id",
            "by_key",
            "by_cover",
            "keys",
            "ordered",
            "pair",
            "boxed",
            "unit_part",
            "point",
            "dots",
            "maybe_dot",
            "anchor",
            "maybe_dots",
            "sides",
        ]
    );
    // `cover` is a union: slots 11 and 12; `maybe_count` follows at 13.
    assert_eq!(shelf[11], ("cover".to_string(), "Cover".to_string(), 11));
    assert_eq!(
        shelf[12],
        ("maybe_count".to_string(), "OptU32".to_string(), 13)
    );
    // `maybe_cover` is a union too.
    assert_eq!(shelf[16], ("books".to_string(), "[Book]".to_string(), 18));
    let Some(Shape::Table(table)) = schema.get("Shelf").map(|t| &t.shape) else {
        panic!("Shelf is a table");
    };
    assert_eq!(table[11].type_voffset(), 26);
    assert_eq!(table[11].voffset(), 28);
    assert_eq!(table[12].voffset(), 30);
}

// Scenario: scalars, strings and the integers of the platform's width.
// `u64` / `i64` are `ulong` / `long`, `usize` is `ulong`, `&str` and
// `String` are `string`.
#[test]
fn scalars_and_strings_map_to_their_schema_types() {
    let schema = every_shape();
    let shelf = fields(&schema, "Shelf");
    assert_eq!(
        shelf[..8].to_vec(),
        field_list(&[
            ("title", "string", 0),
            ("owner", "string", 1),
            ("count", "uint", 2),
            ("big", "ulong", 3),
            ("signed", "long", 4),
            ("index", "ulong", 5),
            ("ratio", "double", 6),
            ("open", "bool", 7),
        ])
    );
}

// Scenario: newtypes – `RootKey(pub PublicKey)`, `PublicKey([u8; 33])`,
// `Serial(pub u32)`. Each is its inner type's field (transparent): no
// table of their own, the name kept in the mapping for the typed layers.
#[test]
fn a_newtype_is_its_inner_types_field() {
    let schema = every_shape();
    let shelf = fields(&schema, "Shelf");
    assert_eq!(shelf[8], ("key".to_string(), "[ubyte]".to_string(), 8));
    assert_eq!(shelf[9], ("serial".to_string(), "uint".to_string(), 9));
    for newtype in ["RootKey", "PublicKey", "Serial"] {
        assert!(schema.get(newtype).is_none(), "{newtype} has a table");
    }
    let Some(Shape::Table(table)) = schema.get("Shelf").map(|t| &t.shape) else {
        panic!("Shelf is a table");
    };
    let Mapped::Newtype { ident, inner } = &table[8].mapped else {
        panic!("key is a newtype: {:?}", table[8].mapped);
    };
    assert_eq!(ident.to_string(), "RootKey");
    assert!(matches!(**inner, Mapped::Newtype { ref ident, .. } if ident == "PublicKey"));
}

// Scenario: a fieldless enum is an `enum : ubyte`; one of 300 variants an
// `enum : ushort`.
#[test]
fn a_fieldless_enum_is_an_enum() {
    let shelf = every_shape();
    assert_eq!(
        shelf.get("Kind").map(|kind| &kind.shape),
        Some(&Shape::Enum {
            repr: Scalar::U8,
            variants: vec!["Novel".to_string(), "Poem".to_string()],
        })
    );
    let variants: String = (0..300).map(|i| format!("V{i},")).collect();
    let wide = self::schema(
        &format!("pub enum Wide {{ {variants} }}"),
        &view("wide", parse_quote!(Wide)),
    );
    assert!(matches!(
        wide.get("Wide").map(|wide| &wide.shape),
        Some(Shape::Enum { repr: Scalar::U16, variants }) if variants.len() == 300
    ));
}

// Scenario: a fieldless enum marked `#[repr(u16)]` – as the generated
// `ViewKind`, which crosses as `u16` – is an `enum : ushort` of however few
// variants; one marked `#[repr(u8)]`, or with another `repr`, an
// `enum : ubyte`.
#[test]
fn a_fieldless_enum_takes_the_width_its_repr_names() {
    let source = r#"
        #[derive(Debug, Clone, Copy)]
        #[repr(u16)]
        pub enum ViewKind { Shelf, Covers }
        #[repr(u8)]
        pub enum Small { One }
        #[repr(C)]
        pub enum Plain { One }
        pub struct Kinds { pub view: ViewKind, pub small: Small, pub plain: Plain, pub name: String }
    "#;
    let schema = self::schema(source, &view("kinds", parse_quote!(Kinds)));
    let repr = |name: &str| match schema.get(name).map(|crossing| &crossing.shape) {
        Some(Shape::Enum { repr, .. }) => *repr,
        other => panic!("`{name}` is no enum: {other:?}"),
    };
    assert_eq!(
        [repr("ViewKind"), repr("Small"), repr("Plain")],
        [Scalar::U16, Scalar::U8, Scalar::U8]
    );
    assert_eq!(
        fields(&schema, "Kinds"),
        field_list(&[
            ("view", "ViewKind", 0),
            ("small", "Small", 1),
            ("plain", "Plain", 2),
            ("name", "string", 3)
        ])
    );
    assert!(emit_fbs(&schema.types).contains("enum ViewKind : ushort { Shelf, Covers }"));
}

// Scenario: an enum with data – a unit, a tuple, a struct variant and one
// holding an empty enum. It is a union of a table per variant,
// `Cover_<Variant>`: the unit variant an empty table, the tuple variant's
// field `field0`, the struct variant's fields by name; the variant holding
// the empty enum is nowhere.
#[test]
fn a_data_enum_is_a_union_of_a_table_per_variant() {
    let schema = every_shape();
    let Some(Shape::Union(members)) = schema.get("Cover").map(|cover| &cover.shape) else {
        panic!("Cover is a union");
    };
    let tables: Vec<&str> = members.iter().map(|m| m.table.as_str()).collect();
    assert_eq!(tables, ["Cover_Plain", "Cover_Printed", "Cover_Painted"]);
    assert_eq!(fields(&schema, "Cover_Plain"), Vec::new());
    assert_eq!(
        fields(&schema, "Cover_Printed"),
        field_list(&[("field0", "string", 0)])
    );
    assert_eq!(
        fields(&schema, "Cover_Painted"),
        field_list(&[("by", "string", 0), ("year", "ushort", 1)])
    );
    assert!(schema.get("Cover_Impossible").is_none());
}

// Scenario: an empty enum `Never`, a field of it and a variant holding it.
// No schema type is named after it, the field is left out of its table and
// the variant out of its union.
#[test]
fn an_empty_enum_is_nowhere() {
    let schema = every_shape();
    assert!(schema.get("Never").is_none());
    assert!(
        !fields(&schema, "Shelf")
            .iter()
            .any(|(name, _, _)| name == "never")
    );
    let fbs = emit_fbs(&schema.types);
    assert!(!fbs.contains("Never"), "{fbs}");
}

// Scenario: options – of a scalar, of a fieldless enum, of a string, of a
// data enum. A scalar's and an enum's sit in a wrapper table `Opt<T> {
// value }` (Dart has no optional scalars); a string's and a union's are
// the field itself, absent for `None`.
#[test]
fn an_option_of_a_scalar_is_a_wrapper_table_and_any_other_an_absent_field() {
    let schema = every_shape();
    let shelf = fields(&schema, "Shelf");
    assert_eq!(shelf[12].1, "OptU32");
    assert_eq!(shelf[13].1, "OptKind");
    assert_eq!(shelf[14].1, "string");
    assert_eq!(shelf[15].1, "Cover");
    assert_eq!(
        fields(&schema, "OptU32"),
        field_list(&[("value", "uint", 0)])
    );
    assert_eq!(
        fields(&schema, "OptKind"),
        field_list(&[("value", "Kind", 0)])
    );
}

// Scenario: vectors – of tables, strings, scalars and enums directly; of a
// data enum, of a vector and of an option each in an entry table
// `<T>Entry { value }` (no vector of unions, no vector of vectors, no
// absent element).
#[test]
fn a_vector_holds_what_it_can_and_wraps_the_rest_in_an_entry() {
    let schema = every_shape();
    let shelf = fields(&schema, "Shelf");
    let of = |name: &str| {
        shelf
            .iter()
            .find(|(field, _, _)| field == name)
            .map(|(_, flat, _)| flat.clone())
            .unwrap_or_default()
    };
    assert_eq!(of("books"), "[Book]");
    assert_eq!(of("tags"), "[string]");
    assert_eq!(of("counts"), "[uint]");
    assert_eq!(of("kinds"), "[Kind]");
    assert_eq!(of("covers"), "[CoverEntry]");
    assert_eq!(of("rows"), "[U32ListEntry]");
    assert_eq!(of("notes"), "[OptStringEntry]");
    assert_eq!(
        fields(&schema, "CoverEntry"),
        field_list(&[("value", "Cover", 0)])
    );
    assert_eq!(
        fields(&schema, "U32ListEntry"),
        field_list(&[("value", "[uint]", 0)])
    );
    assert_eq!(
        fields(&schema, "OptStringEntry"),
        field_list(&[("value", "string", 0)])
    );
}

// Scenario: bytes – `Vec<u8>`, `[u8; 32]`, `&[u8]`, `uuid::Uuid`. Each is
// `[ubyte]` (Dart reads no fixed arrays; the reader checks a length).
#[test]
fn bytes_arrays_and_uuids_are_ubyte_vectors() {
    let schema = every_shape();
    let shelf = fields(&schema, "Shelf");
    for name in ["bytes", "hash", "borrowed_bytes", "id"] {
        let flat = shelf
            .iter()
            .find(|(field, _, _)| field == name)
            .map(|(_, flat, _)| flat.as_str());
        assert_eq!(flat, Some("[ubyte]"), "{name}");
    }
}

// Scenario: maps and sets – `HashMap<RootKey, u32>`, `HashMap<Cover,
// Vec<Book>>` (a data-enum key), `HashSet<RootKey>`, `BTreeMap<u32,
// String>`. A map is a vector of entry tables `<K><V>Entry { key, value }`
// (a union key taking two slots), a set a vector of its elements.
#[test]
fn a_map_is_a_vector_of_entries_and_a_set_a_vector() {
    let schema = every_shape();
    let shelf = fields(&schema, "Shelf");
    let of = |name: &str| {
        shelf
            .iter()
            .find(|(field, _, _)| field == name)
            .map(|(_, flat, _)| flat.clone())
            .unwrap_or_default()
    };
    assert_eq!(of("by_key"), "[RootKeyU32Entry]");
    assert_eq!(of("by_cover"), "[CoverBookListEntry]");
    assert_eq!(of("keys"), "[RootKeyEntry]");
    assert_eq!(of("ordered"), "[U32StringEntry]");
    assert_eq!(
        fields(&schema, "RootKeyU32Entry"),
        field_list(&[("key", "[ubyte]", 0), ("value", "uint", 1)])
    );
    assert_eq!(
        fields(&schema, "CoverBookListEntry"),
        field_list(&[("key", "Cover", 0), ("value", "[Book]", 2)])
    );
}

// Scenario: a tuple `(RootKey, Book)`, a tuple struct `Point(i32, i32)`, a
// unit struct `Marker` and `Box<Book>`. The tuple is a table
// `<A><B>Tuple { field0, field1 }`, the tuple struct – its fields
// fixed-size – a struct of `field0`, `field1`, the unit struct an empty
// table; the box is its content.
#[test]
fn tuples_tuple_structs_unit_structs_and_boxes() {
    let schema = every_shape();
    let shelf = fields(&schema, "Shelf");
    let of = |name: &str| {
        shelf
            .iter()
            .find(|(field, _, _)| field == name)
            .map(|(_, flat, _)| flat.clone())
            .unwrap_or_default()
    };
    assert_eq!(of("pair"), "RootKeyBookTuple");
    assert_eq!(
        fields(&schema, "RootKeyBookTuple"),
        field_list(&[("field0", "[ubyte]", 0), ("field1", "Book", 1)])
    );
    assert_eq!(of("point"), "Point");
    assert_eq!(
        struct_fields(&schema, "Point"),
        (
            part_list(&[("field0", "int", 0), ("field1", "int", 4)]),
            8,
            4
        )
    );
    assert_eq!(of("unit_part"), "Marker");
    assert_eq!(fields(&schema, "Marker"), Vec::new());
    assert_eq!(of("boxed"), "Book");
}

// Scenario: structs all of whose fields are fixed-size – floats, a
// fieldless enum, an array of `u16`, a nested struct, a newtype over an
// `f64`, a `bool`, an array of structs. Each is a `struct`, laid out as
// flatc lays it out: a field at the next offset of its alignment (`weight`
// after 4 bytes of padding), an array's elements one after the other as
// fields `<name>_<i>`, the size padded to the largest alignment; the `.fbs`
// declares `Dot` before `Anchor`, which holds it. A struct in a table is
// its field, absent for `None`; in a vector one block of them; an `Option`
// of one in a vector in an entry table. A newtype over a struct is the
// struct. A struct holding a string, a unit struct, one over
// `MOST_STRUCT_BYTES` and one holding an array of arrays stay tables.
#[test]
fn a_struct_of_fixed_size_fields_is_laid_out_as_flatc_lays_it_out() {
    let schema = every_shape();
    assert_eq!(
        struct_fields(&schema, "Dot"),
        (
            part_list(&[
                ("x", "float", 0),
                ("y", "float", 4),
                ("pressure", "float", 8),
                ("tool", "Tool", 12),
                ("tilt_0", "ushort", 14),
                ("tilt_1", "ushort", 16),
            ]),
            20,
            4
        )
    );
    assert_eq!(
        struct_fields(&schema, "Anchor"),
        (
            part_list(&[
                ("at", "Dot", 0),
                ("weight", "double", 24),
                ("pinned", "bool", 32),
                ("ends_0", "Dot", 36),
                ("ends_1", "Dot", 56),
            ]),
            80,
            8
        )
    );
    let shelf = fields(&schema, "Shelf");
    let of = |name: &str| {
        shelf
            .iter()
            .find(|(field, _, _)| field == name)
            .map(|(_, flat, _)| flat.clone())
            .unwrap_or_default()
    };
    assert_eq!(of("dots"), "[Dot]");
    assert_eq!(of("maybe_dot"), "Dot");
    assert_eq!(of("anchor"), "Anchor");
    assert_eq!(of("maybe_dots"), "[OptDotEntry]");
    assert_eq!(
        fields(&schema, "OptDotEntry"),
        field_list(&[("value", "Dot", 0)])
    );
    let fbs = emit_fbs(&schema.types);
    let dot = "struct Dot {\n  x: float;\n  y: float;\n  pressure: float;\n  tool: Tool;\n  \
               tilt_0: ushort;\n  tilt_1: ushort;\n}\n";
    let anchor = "struct Anchor {\n  at: Dot;\n  weight: double;\n  pinned: bool;\n  \
                  ends_0: Dot;\n  ends_1: Dot;\n}\n";
    let (Some(dot_at), Some(anchor_at)) = (fbs.find(dot), fbs.find(anchor)) else {
        panic!("the structs are declared:\n{fbs}");
    };
    assert!(
        dot_at < anchor_at,
        "`Dot` is declared before `Anchor`:\n{fbs}"
    );

    let source = "
        pub struct Holder {
            pub named: Named, pub marker: Marker, pub big: Big, pub nested: Nested,
            pub wrapped: Wrapped, pub dots: Vec<Wrapped>,
        }
        pub struct Named { pub x: f32, pub name: String }
        pub struct Marker;
        pub struct Big { pub bytes: [u8; 257] }
        pub struct Nested { pub rows: [[u8; 2]; 2] }
        pub struct Wrapped(pub Dot);
        pub struct Dot { pub x: f32 }
    ";
    let schema = self::schema(source, &view("holder", parse_quote!(Holder)));
    let shape = |name: &str| match schema.get(name).map(|crossing| &crossing.shape) {
        Some(Shape::Table(_)) => "table",
        Some(Shape::Struct(_)) => "struct",
        other => panic!("`{name}` is neither: {other:?}"),
    };
    assert_eq!(
        ["Holder", "Named", "Marker", "Big", "Nested", "Dot"].map(shape),
        ["table", "table", "table", "table", "table", "struct"]
    );
    assert_eq!(amboss_schema::MOST_STRUCT_BYTES, 256);
    assert_eq!(
        fields(&schema, "Holder"),
        field_list(&[
            ("named", "Named", 0),
            ("marker", "Marker", 1),
            ("big", "Big", 2),
            ("nested", "Nested", 3),
            ("wrapped", "Dot", 4),
            ("dots", "[Dot]", 5),
        ])
    );
}

// Scenario: the fixture holds `Unreached`, which no root reaches. It is not
// in the schema.
#[test]
fn an_unreached_type_is_not_in_the_schema() {
    let schema = every_shape();
    assert!(schema.get("Unreached").is_none());
    assert!(!emit_fbs(&schema.types).contains("Unreached"));
}

// Scenario: views – one returning a struct, one a vector, one an option of
// a scalar. The struct's own table is the first view's root; the others
// get a table `View_<View> { value }`.
#[test]
fn a_view_is_rooted_in_its_struct_or_a_wrapper() {
    let roots = Roots {
        views: vec![
            view_root("shelf", parse_quote!(Book)),
            view_root("all_books", parse_quote!(Vec<Book>)),
            view_root("book_count", parse_quote!(Option<u32>)),
        ],
        ..Roots::default()
    };
    let schema = schema(EVERY_SHAPE, &roots);
    let roots: Vec<(String, String)> = schema
        .views
        .iter()
        .map(|view| (view.view.to_string(), view.table.clone()))
        .collect();
    assert_eq!(
        roots,
        [
            ("shelf", "Book"),
            ("all_books", "View_AllBooks"),
            ("book_count", "View_BookCount"),
        ]
        .map(|(view, table)| (view.to_string(), table.to_string()))
    );
    assert_eq!(
        fields(&schema, "View_AllBooks"),
        field_list(&[("value", "[Book]", 0)])
    );
    assert_eq!(
        fields(&schema, "View_BookCount"),
        field_list(&[("value", "OptU32", 0)])
    );
}

// Scenario: a view the shell pulls with two arguments – a fieldless enum
// and an optional scalar – and one without. The first's arguments are a
// table `ViewArgs_<View>`, a field per parameter in their order; the
// second has none. Reached without its return (the reader's roots), the
// view's arguments are in the schema and its root is not.
#[test]
fn a_views_arguments_are_a_table_of_their_own() {
    let books_of = ViewRoot {
        name: parse_quote!(books_of),
        params: vec![
            (parse_quote!(kind), parse_quote!(Kind)),
            (parse_quote!(from), parse_quote!(Option<u32>)),
        ],
        returns: Some(parse_quote!(Vec<Book>)),
    };
    let roots = Roots {
        views: vec![books_of.clone(), view_root("shelf", parse_quote!(Book))],
        ..Roots::default()
    };
    let schema = schema(EVERY_SHAPE, &roots);
    assert_eq!(
        amboss_schema::view_args_table(&parse_quote!(books_of)),
        "ViewArgs_BooksOf"
    );
    assert_eq!(
        fields(&schema, "ViewArgs_BooksOf"),
        field_list(&[("kind", "Kind", 0), ("from", "OptU32", 1)])
    );
    assert!(schema.get("ViewArgs_Shelf").is_none());

    let incoming = Roots {
        views: vec![ViewRoot {
            returns: None,
            ..books_of
        }],
        ..Roots::default()
    };
    let schema = self::schema(EVERY_SHAPE, &incoming);
    assert!(schema.views.is_empty(), "{:?}", schema.views);
    assert!(schema.get("ViewArgs_BooksOf").is_some());
    assert!(schema.get("View_BooksOf").is_none());
    assert!(schema.get("Book").is_none());
}

/// Two models' commands and queries, as the generator hands them.
fn calls() -> Roots {
    Roots {
        models: vec![
            ModelRoots {
                model: parse_quote!(ShelfModel),
                commands: vec![
                    CallRoot {
                        name: parse_quote!(add_book),
                        params: vec![
                            (parse_quote!(title), parse_quote!(String)),
                            (parse_quote!(cover), parse_quote!(Cover)),
                        ],
                        returns: None,
                    },
                    CallRoot {
                        name: parse_quote!(clear),
                        params: Vec::new(),
                        returns: None,
                    },
                ],
                queries: vec![CallRoot {
                    name: parse_quote!(count_of),
                    params: vec![(parse_quote!(kind), parse_quote!(Kind))],
                    returns: Some(parse_quote!(u32)),
                }],
            },
            ModelRoots {
                model: parse_quote!(TallyModel),
                commands: vec![CallRoot {
                    name: parse_quote!(count),
                    params: vec![(parse_quote!(by), parse_quote!(Option<u32>))],
                    returns: None,
                }],
                queries: Vec::new(),
            },
        ],
        ..Roots::default()
    }
}

// Scenario: two models, the first with two commands and a query, the
// second with a command. Each command is a table of its parameters by name
// (`ShelfModelCommand_AddBook`), each model's commands a union, the models
// the union `Event` of a table `Event_<Model>` each, rooted in
// `EventMessage` – what a shell emits; the query the same under
// `QueryMessage` (`Query`, `Query_<Model>`), its result a
// table `<Model>QueryOutcome_<Query> { value }`.
#[test]
fn commands_and_queries_are_tables_in_unions_under_a_message() {
    let schema = schema(EVERY_SHAPE, &calls());
    assert_eq!(
        fields(&schema, "ShelfModelCommand_AddBook"),
        field_list(&[("title", "string", 0), ("cover", "Cover", 1)])
    );
    assert_eq!(fields(&schema, "ShelfModelCommand_Clear"), Vec::new());
    let members = |union: &str| match schema.get(union).map(|u| &u.shape) {
        Some(Shape::Union(members)) => members
            .iter()
            .map(|member| member.table.clone())
            .collect::<Vec<_>>(),
        shape => panic!("`{union}` is no union: {shape:?}"),
    };
    assert_eq!(
        members("ShelfModelCommand"),
        ["ShelfModelCommand_AddBook", "ShelfModelCommand_Clear"]
    );
    assert_eq!(members("Event"), ["Event_ShelfModel", "Event_TallyModel"]);
    assert_eq!(
        fields(&schema, "Event_ShelfModel"),
        field_list(&[("command", "ShelfModelCommand", 0)])
    );
    assert_eq!(
        fields(&schema, "EventMessage"),
        field_list(&[("event", "Event", 0)])
    );
    assert_eq!(
        fields(&schema, "TallyModelCommand_Count"),
        field_list(&[("by", "OptU32", 0)])
    );
    assert_eq!(members("Query"), ["Query_ShelfModel"]);
    assert_eq!(
        fields(&schema, "ShelfModelQuery_CountOf"),
        field_list(&[("kind", "Kind", 0)])
    );
    assert_eq!(
        fields(&schema, "QueryMessage"),
        field_list(&[("query", "Query", 0)])
    );
    assert_eq!(
        fields(&schema, "ShelfModelQueryOutcome_CountOf"),
        field_list(&[("value", "uint", 0)])
    );
}

// Scenario: the error the generator writes, handed in as its own item,
// holding a domain error of the scan. It is a union under `ErrorMessage`,
// beside its display text (`message`, after the union's two slots), the
// domain error's union reached through it.
#[test]
fn the_error_is_a_union_under_the_error_message() {
    let generated: Vec<syn::Item> = vec![parse_quote! {
        pub enum ProcessingError {
            ShelfModelError(ShelfModelError),
            NotPersisted { error: String, url: String },
            OutsideJobRun,
        }
    }];
    let source = format!("{EVERY_SHAPE} pub enum ShelfModelError {{ Full {{ at: u32 }}, Torn }}");
    let roots = Roots {
        error: Some(parse_quote!(ProcessingError)),
        ..Roots::default()
    };
    let schema = reachable(&registry(&source), &generated, &roots).expect("the error maps");
    assert_eq!(
        fields(&schema, "ErrorMessage"),
        field_list(&[("error", "ProcessingError", 0), ("message", "string", 2)])
    );
    assert_eq!(
        fields(&schema, "ProcessingError_ShelfModelError"),
        field_list(&[("field0", "ShelfModelError", 0)])
    );
    assert_eq!(
        fields(&schema, "ShelfModelError_Full"),
        field_list(&[("at", "uint", 0)])
    );
    assert!(schema.get("ProcessingError_OutsideJobRun").is_some());
}

// Scenario: what a shell opens the app with – the type marked
// `#[amboss::shell_open]` – is rooted in `OpenMessage { open }`, the types
// it holds reached through it; an app without one has no `OpenMessage`.
#[test]
fn the_open_message_roots_the_marked_type() {
    let roots = Roots {
        open: Some(parse_quote!(Opening)),
        ..Roots::default()
    };
    let schema = schema(EVERY_SHAPE, &roots);
    assert_eq!(
        fields(&schema, "OpenMessage"),
        field_list(&[("open", "Opening", 0)])
    );
    assert_eq!(
        fields(&schema, "Opening"),
        field_list(&[
            ("path", "string", 0),
            ("kind", "Kind", 1),
            ("cover", "Cover", 2)
        ])
    );
    assert!(schema.get("Cover_Painted").is_some());
    assert!(every_shape().get("OpenMessage").is_none());
}

// Scenario: the open's answer is rooted in `OpenAnswer { constants,
// outcome }` – the app's constants (`#[amboss::shell_start]`'s value), the
// types they hold reached through them, and the union of the views pulled
// at the open and the failure, which says why in a fieldless enum –, the
// views a shell names at the open in
// `OpenViews { views }`. An app without constants has an answer without
// the field; the reader's side reaches no answer, the writer's no views.
#[test]
fn the_open_answer_holds_the_constants_and_the_outcome() {
    let mut generated: Vec<syn::Item> = vec![parse_quote! {
        pub enum ProcessingError { NotPersisted { error: String, url: String } }
    }];
    generated.extend(open_items());
    let roots = Roots {
        answer: Some(AnswerRoot {
            constants: Some(parse_quote!(Constants)),
        }),
        open_views: true,
        ..Roots::default()
    };
    let schema = reachable(&registry(EVERY_SHAPE), &generated, &roots).expect("it maps");
    assert_eq!(
        fields(&schema, "OpenAnswer"),
        field_list(&[("constants", "Constants", 0), ("outcome", "OpenOutcome", 1)])
    );
    assert_eq!(
        fields(&schema, "Constants"),
        field_list(&[
            ("palette", "[Swatch]", 0),
            ("margin", "uint", 1),
            ("title", "string", 2)
        ])
    );
    assert!(matches!(
        schema.get("Swatch").map(|swatch| &swatch.shape),
        Some(Shape::Struct(_))
    ));
    let Some(Shape::Union(members)) = schema.get("OpenOutcome").map(|outcome| &outcome.shape)
    else {
        panic!("OpenOutcome is a union");
    };
    let tables: Vec<&str> = members.iter().map(|m| m.table.as_str()).collect();
    assert_eq!(tables, ["OpenOutcome_Opened", "OpenOutcome_Failed"]);
    assert_eq!(
        fields(&schema, "OpenOutcome_Opened"),
        field_list(&[("views", "[OpenedView]", 0)])
    );
    assert_eq!(
        fields(&schema, "OpenOutcome_Failed"),
        field_list(&[
            ("error", "ProcessingError", 0),
            ("message", "string", 2),
            ("reason", "OpenFailure", 3),
            ("may_open_again", "bool", 4)
        ])
    );
    assert!(matches!(
        schema.get("OpenFailure").map(|reason| &reason.shape),
        Some(Shape::Enum { variants, .. }) if variants == &[
            "StorageFull",
            "NoAccess",
            "Unreadable",
            "NewerVersion",
            "ShellMistake",
            "Panicked",
            "Other",
        ]
    ));
    assert_eq!(
        fields(&schema, "OpenedView"),
        field_list(&[
            ("kind", "ushort", 0),
            ("args_digest", "[ubyte]", 1),
            ("bytes", "[ubyte]", 2),
            ("digest", "[ubyte]", 3)
        ])
    );
    assert_eq!(
        fields(&schema, "OpenViews"),
        field_list(&[("views", "[OpenView]", 0)])
    );
    assert_eq!(
        fields(&schema, "OpenView"),
        field_list(&[("kind", "ushort", 0), ("args", "[ubyte]", 1)])
    );

    let without = Roots {
        answer: Some(AnswerRoot { constants: None }),
        ..Roots::default()
    };
    let schema = reachable(&registry(EVERY_SHAPE), &generated, &without).expect("it maps");
    assert_eq!(
        fields(&schema, "OpenAnswer"),
        field_list(&[("outcome", "OpenOutcome", 0)])
    );
    assert!(schema.get("OpenViews").is_none());
    assert!(schema.get("Constants").is_none());

    let reader = Roots {
        open_views: true,
        ..Roots::default()
    };
    let schema = reachable(&registry(EVERY_SHAPE), &generated, &reader).expect("it maps");
    assert!(schema.get("OpenAnswer").is_none());
    assert!(schema.get("OpenedView").is_none());
    assert!(schema.get("OpenView").is_some());
}

// Scenario: types no shell can read – a generic struct, a type the scan
// does not hold, a `u128`, an option of an option. Every one is a problem,
// all named at once with where they are.
#[test]
fn what_cannot_be_mapped_is_refused_naming_where() {
    let source = "
        pub struct Odd {
            pub wrapped: Wrapper<u32>,
            pub elsewhere: Instant,
            pub huge: u128,
            pub twice: Option<Option<u32>>,
        }
        pub struct Wrapper<T> { pub inner: T }
    ";
    let error = refused(source, &view("odd", parse_quote!(Odd)));
    assert_eq!(
        error.problems,
        [
            "`Odd.elsewhere`: `Instant` is neither a struct nor an enum of the crate's scan or of a contract it names",
            "`Odd.huge`: `u128` is neither a struct nor an enum of the crate's scan or of a contract it names",
            "`Odd.twice`: an `Option` of an `Option` has two `None`s",
            "`Odd.wrapped`: `Wrapper<u32>` is generic; a crossing type is plain data",
        ]
    );
}

/// A worded type (`#[amboss::worded]`) a view holds – in a vector, in an
/// option, nested in a table of the view's – beside a field that crosses
/// as it is.
const WORDED: &str = r#"
    pub struct Desk { pub told: Vec<Notice>, pub latest: Option<Notice>, pub pinned: Pinned, pub count: u32 }
    pub struct Pinned { pub notice: Notice, pub at: u32 }

    #[amboss::worded]
    pub enum Notice { Saved { count: u32 }, Lost }
"#;

/// The phrases' part as the catalog writes it (`amboss_i18n_catalog`'s
/// `Catalog::schema_part`) for two texts: `lost` without values, `saved`
/// with a number – the union `TextPhrase` of a table each.
fn phrases_part() -> Schema {
    let union: syn::Ident = parse_quote!(TextPhrase);
    let table = |variant: &str, fields: Vec<Field>| CrossingType {
        name: format!("{PHRASE_UNION}_{variant}"),
        origin: Origin::Variant {
            owner: union.clone(),
            variant: syn::Ident::new(variant, proc_macro2::Span::call_site()),
        },
        shape: Shape::Table(fields),
    };
    Schema {
        types: vec![
            CrossingType {
                name: PHRASE_UNION.to_string(),
                origin: Origin::Generated {
                    ident: union.clone(),
                },
                shape: Shape::Union(vec![
                    UnionMember {
                        variant: parse_quote!(Lost),
                        table: "TextPhrase_Lost".to_string(),
                    },
                    UnionMember {
                        variant: parse_quote!(Saved),
                        table: "TextPhrase_Saved".to_string(),
                    },
                ]),
            },
            table("Lost", Vec::new()),
            table(
                "Saved",
                vec![Field {
                    name: "count".to_string(),
                    member: Some(syn::Member::Named(parse_quote!(count))),
                    mapped: Mapped::Scalar {
                        scalar: Scalar::I64,
                        width: Width::Exact,
                    },
                    flat: FlatType::Scalar(Scalar::I64),
                    slot: 0,
                }],
            ),
        ],
        views: Vec::new(),
        shell_fns: Vec::new(),
        withheld: BTreeSet::new(),
    }
}

/// The view `desk` holding worded values, the phrases' part merged in: what
/// a shell reads of it.
fn worded_schema() -> Schema {
    schema(WORDED, &view("desk", parse_quote!(Desk)))
        .merged(phrases_part())
        .and_then(Schema::phrased)
        .expect("the parts agree")
}

// Scenario: a worded type a view holds – in a vector, in an option, nested
// in a table – crosses as the union `TextPhrase` of the phrases' part:
// each field holds the union (two slots, its tag and its table), a vector
// of it an entry each; the worded type is no type of the schema, its own
// fields cross nowhere; the view's other fields as they are.
#[test]
fn a_worded_type_in_a_view_is_the_phrase_union() {
    let schema = schema(WORDED, &view("desk", parse_quote!(Desk)));
    assert_eq!(
        fields(&schema, "Desk"),
        field_list(&[
            ("told", "[NoticeEntry]", 0),
            ("latest", "TextPhrase", 1),
            ("pinned", "Pinned", 3),
            ("count", "uint", 4),
        ])
    );
    assert_eq!(
        fields(&schema, "Pinned"),
        field_list(&[("notice", "TextPhrase", 0), ("at", "uint", 2)])
    );
    assert_eq!(
        fields(&schema, "NoticeEntry"),
        field_list(&[("value", "TextPhrase", 0)])
    );
    assert!(schema.get("Notice").is_none());
    assert!(schema.get("Notice_Saved").is_none());
    assert_eq!(
        schema.worded(),
        vec![parse_quote!(Notice)] as Vec<syn::Ident>
    );
}

// Scenario: a schema holding a worded type is no shell's without the
// phrases' part: `phrased` names the type and the part; with the part
// merged in it is the schema as it was, and so is a schema that words
// nothing.
#[test]
fn a_worded_type_needs_the_phrases_part() {
    let unphrased = schema(WORDED, &view("desk", parse_quote!(Desk)));
    let Err(error) = unphrased.clone().phrased() else {
        panic!("a worded type without its phrases");
    };
    assert_eq!(
        error.problems,
        [
            "`Notice` is marked `#[amboss::worded]`: it crosses as its phrase, the union \
          `TextPhrase` of the phrases' part – merge it in (`amboss_i18n_catalog`'s \
          `Catalog::schema_part`)"
        ]
    );
    let merged = unphrased.merged(phrases_part()).expect("the parts agree");
    let fbs = emit_fbs(&merged.types);
    assert_eq!(
        merged.phrased().map(|schema| emit_fbs(&schema.types)),
        Ok(fbs)
    );
    let plain = schema(EVERY_SHAPE, &view("shelf", parse_quote!(Shelf<'a>)));
    let fbs = emit_fbs(&plain.types);
    assert_eq!(
        plain.phrased().map(|schema| emit_fbs(&schema.types)),
        Ok(fbs)
    );
}

// Scenario: a worded type anywhere but in a view – a command's, a query's
// or a view's parameter, a query's result, a shell function's parameter or
// result, a type of the schema's own – is refused: no shell sends one, and
// only a pull is written with the app's phrasing. Each place is named.
#[test]
fn a_worded_type_outside_a_view_is_refused_naming_where() {
    let roots = Roots {
        models: vec![ModelRoots {
            model: parse_quote!(DeskModel),
            commands: vec![CallRoot {
                name: parse_quote!(tell),
                params: vec![(parse_quote!(notice), parse_quote!(Notice))],
                returns: None,
            }],
            queries: vec![CallRoot {
                name: parse_quote!(latest),
                params: Vec::new(),
                returns: Some(parse_quote!(Option<Notice>)),
            }],
        }],
        views: vec![ViewRoot {
            name: parse_quote!(told_since),
            params: vec![(parse_quote!(after), parse_quote!(Pinned))],
            returns: Some(parse_quote!(u32)),
        }],
        shell_fns: vec![ShellFnRoot {
            name: parse_quote!(worded),
            params: Some(vec![(parse_quote!(notice), parse_quote!(Notice))]),
            returns: Some(parse_quote!(Vec<Notice>)),
        }],
        ..Roots::default()
    };
    let error = refused(WORDED, &roots);
    let why_sent = "a worded type crosses in a view only, as its phrase; a shell never sends one";
    let why_pulled = "a worded type crosses in a view only, as its phrase; only a pulled view is \
                      written with the app's phrasing";
    assert_eq!(
        error.problems,
        [
            format!(
                "the parameters of `DeskModel::tell`: `notice` holds `Notice`, marked \
                 `#[amboss::worded]` – {why_sent}"
            ),
            format!(
                "the parameters of the shell function `worded`: `notice` holds `Notice`, marked \
                 `#[amboss::worded]` – {why_sent}"
            ),
            format!(
                "the parameters of the view `told_since`: `Pinned.notice` holds `Notice`, marked \
                 `#[amboss::worded]` – {why_sent}"
            ),
            format!(
                "the result of `DeskModel::latest`: `value` holds `Notice`, marked \
                 `#[amboss::worded]` – {why_pulled}"
            ),
            format!(
                "the result of the shell function `worded`: `value` holds `Notice`, marked \
                 `#[amboss::worded]` – {why_pulled}"
            ),
        ]
    );
}

/// Types whose values are never printed (`#[amboss::withheld]`), of every
/// shape a shell reads and sends – a newtype, a table, a struct of
/// fixed-size fields, an enum, a union –, held in a field, a list, an
/// option, a map, a tuple, a struct, an unmarked union's payload and a
/// query's result.
const WITHHELD: &str = r#"
    #[amboss::withheld]
    pub struct CaseKey(pub Vec<u8>);

    #[amboss::withheld]
    pub struct Loan { pub borrower: String, pub until: Option<u64>, pub key: CaseKey }

    #[amboss::withheld]
    pub struct Combination { pub left: u16, pub right: u16 }

    #[amboss::withheld]
    pub enum Shade { Dark, Light }

    #[amboss::withheld]
    pub enum Access { Open, Key(CaseKey), Word { word: String } }

    pub enum CaseState { Shut, Opened(CaseKey), Lent { loan: Loan, shade: Shade } }

    pub struct Hinge { pub combination: Combination, pub turns: u32 }

    pub struct CaseView {
        pub state: CaseState,
        pub keys: Vec<CaseKey>,
        pub spare: Option<CaseKey>,
        pub loans: Vec<Loan>,
        pub lent: Option<Loan>,
        pub by_shelf: BTreeMap<u32, CaseKey>,
        pub pair: (u32, CaseKey),
        pub hinge: Hinge,
        pub combinations: Vec<Combination>,
        pub shade: Shade,
        pub shades: Vec<Shade>,
        pub access: Access,
        pub accesses: Vec<Access>,
    }

    #[amboss::withheld]
    pub struct NeverSent(pub u32);
"#;

/// A case of withheld values: the view, a command sending a key and an
/// access, a query answered with a key.
fn withheld_roots() -> Roots {
    Roots {
        views: vec![view_root("case", parse_quote!(CaseView))],
        models: vec![ModelRoots {
            model: parse_quote!(CaseModel),
            commands: vec![CallRoot {
                name: parse_quote!(unlock),
                params: vec![
                    (parse_quote!(key), parse_quote!(CaseKey)),
                    (parse_quote!(access), parse_quote!(Access)),
                ],
                returns: None,
            }],
            queries: vec![CallRoot {
                name: parse_quote!(key),
                params: vec![(parse_quote!(shelf), parse_quote!(u32))],
                returns: Some(parse_quote!(CaseKey)),
            }],
        }],
        ..Roots::default()
    }
}

fn withheld_schema() -> Schema {
    schema(WITHHELD, &withheld_roots())
}

/// The schema of [`WITHHELD`] with no type marked.
fn unmarked_schema() -> Schema {
    schema(
        &WITHHELD.replace("#[amboss::withheld]", ""),
        &withheld_roots(),
    )
}

// Scenario: types marked `#[amboss::withheld]`, each shape reached by what
// a shell reads or sends – a newtype, no type of the schema, among them –:
// the schema names them, none that is not reached, none unmarked; a marked
// enum's members' tables are withheld as the enum. The types are the same
// as without the marks, and so is the `.fbs`: the bytes do not change.
#[test]
fn the_schema_names_the_withheld_types_it_reaches() {
    let marked = withheld_schema();
    let names: Vec<&str> = marked.withheld.iter().map(String::as_str).collect();
    assert_eq!(names, ["Access", "CaseKey", "Combination", "Loan", "Shade"]);
    let withheld_as = |name: &str| {
        let crossing = marked.get(name).expect("a type of the schema");
        marked.withheld_as(crossing)
    };
    assert_eq!(withheld_as("Loan").as_deref(), Some("Loan"));
    assert_eq!(withheld_as("Combination").as_deref(), Some("Combination"));
    assert_eq!(withheld_as("Access").as_deref(), Some("Access"));
    assert_eq!(withheld_as("Access_Word").as_deref(), Some("Access"));
    assert_eq!(withheld_as("CaseView"), None);
    assert_eq!(withheld_as("CaseState_Opened"), None);

    let unmarked = unmarked_schema();
    assert!(unmarked.withheld.is_empty());
    assert_eq!(marked.types, unmarked.types);
    assert_eq!(emit_fbs(&marked.types), emit_fbs(&unmarked.types));
}

// Scenario: a schema holding withheld types merged with a part that holds
// another: both parts' are withheld.
#[test]
fn a_merged_schema_withholds_what_either_part_does() {
    let part = schema(
        "#[amboss::withheld] pub struct Word { pub word: String }",
        &Roots {
            types: vec![parse_quote!(Word)],
            ..Roots::default()
        },
    );
    let merged = withheld_schema().merged(part).expect("the parts agree");
    assert!(merged.withheld.contains("CaseKey"));
    assert!(merged.withheld.contains("Word"));
}

// Scenario: a type marked under `cfg_attr`: the layers are written from the
// source, whatever the core's cfgs are, so the mark is refused – beside one
// that stands always, too.
#[test]
fn a_withheld_mark_under_a_cfg_is_refused() {
    let refused = refused(
        r#"
            pub struct Case { pub key: CaseKey, pub word: Word }
            #[cfg_attr(not(test), amboss::withheld)]
            pub struct CaseKey(pub Vec<u8>);
            #[amboss::withheld]
            #[cfg_attr(test, derive(Clone), amboss::withheld)]
            pub struct Word { pub word: String }
        "#,
        &view("case", parse_quote!(Case)),
    );
    assert_eq!(
        refused.problems,
        ["CaseKey", "Word"].map(|name| format!(
            "`{name}` is marked `#[amboss::withheld]` under `cfg_attr`: the typed layers are \
             written whatever the core's cfgs are – mark it always"
        ))
    );
}

// Scenario: an enum `Shape` with a variant `Circle` beside a struct
// `ShapeCircle`. Dart's reader names the variant's table `ShapeCircle`
// too: refused, naming both.
#[test]
fn two_types_whose_readers_share_a_name_are_refused() {
    let source = "
        pub struct Drawing { pub shape: Shape, pub circle: ShapeCircle }
        pub enum Shape { Circle(u32), Square }
        pub struct ShapeCircle { pub radius: u32 }
    ";
    assert_eq!(
        refused_names(source, &view("drawing", parse_quote!(Drawing))),
        [told(
            "Circle",
            "is taken by the generated Dart code",
            "variant `Circle` of `Shape` (crate::fixture:3:26)",
            &[
                "clashes with struct `ShapeCircle` (crate::fixture:4:20): the readers of both \
                     name a type `ShapeCircle`",
            ],
        )]
    );
}

// Scenario: a table holding a union `cover` beside a field `cover_type` –
// the name the union's type tag takes. Refused, naming the field.
#[test]
fn a_field_named_as_a_unions_type_tag_is_refused() {
    let source =
        format!("{EVERY_SHAPE} pub struct Clash {{ pub cover: Cover, pub cover_type: u8 }}");
    assert_eq!(
        refused_names(&source, &view("clash", parse_quote!(Clash))),
        [told(
            "cover_type",
            "is taken by the generated Dart and Swift code",
            "field `cover_type` of `Clash` (crate::fixture:91:43)",
            &[
                "clashes with field `cover` of `Clash` (crate::fixture:91:25): flatc's Swift \
                     reader names an accessor of both `coverType`",
                "clashes with field `cover` of `Clash` (crate::fixture:91:25): the `.fbs` \
                     names the type of the union so",
            ],
        )]
    );
}

// Scenario: a union field whose own name ends in `_type` (`mime_type`).
// Its tag is `mime_type_type`, no other field's name: mapped.
#[test]
fn a_union_field_may_end_in_type() {
    let source = format!("{EVERY_SHAPE} pub struct Asset {{ pub mime_type: Cover }}");
    let schema = schema(&source, &view("asset", parse_quote!(Asset)));
    assert_eq!(
        fields(&schema, "Asset"),
        field_list(&[("mime_type", "Cover", 0)])
    );
}

// Scenario: fields flatc's code of a shell does not compile with – unions
// named as keywords flatc's Swift escapes (`left`, `right`, `in`) or its
// Dart (`on`, `in`), fields flatc's Dart names `fb`, as a member of
// `Object` (`to_string`, `hash_code`) or private (`_hidden`), on a table
// and on a struct, an array's elements too. The `.fbs` names each
// `amboss_<name>`, at its slot or its offset as before; the schema keeps
// the app's name for the typed layers, and any other field keeps its own.
#[test]
fn a_field_flatc_cannot_take_is_renamed_in_the_fbs() {
    let schema = every_shape();
    let fbs = emit_fbs(&schema.types);
    for declared in [
        "table Sides {\n  amboss_left: Cover;\n  amboss_right: Cover;\n  amboss_on: Cover;\n  \
         amboss_in: Cover;\n  amboss_fb: Cover;\n  amboss_to_string: uint;\n  \
         amboss__hidden: uint;\n  grip: Grip;\n}\n",
        "struct Grip {\n  amboss_fb: ubyte;\n  amboss_hash_code: ushort;\n  \
         amboss__hidden_0: ubyte;\n  amboss__hidden_1: ubyte;\n}\n",
        "  cover: Cover;\n",
    ] {
        assert!(
            fbs.contains(declared),
            "the `.fbs` lacks `{declared}`:\n{fbs}"
        );
    }
    assert_eq!(
        fields(&schema, "Sides"),
        field_list(&[
            ("left", "Cover", 0),
            ("right", "Cover", 2),
            ("on", "Cover", 4),
            ("in", "Cover", 6),
            ("fb", "Cover", 8),
            ("to_string", "uint", 10),
            ("_hidden", "uint", 11),
            ("grip", "Grip", 12),
        ])
    );
    assert_eq!(
        struct_fields(&schema, "Grip"),
        (
            part_list(&[
                ("amboss_fb", "ubyte", 0),
                ("amboss_hash_code", "ushort", 2),
                ("amboss__hidden_0", "ubyte", 4),
                ("amboss__hidden_1", "ubyte", 5),
            ]),
            6,
            2
        )
    );
}

// Scenario: a union `in` – `amboss_in` in the `.fbs` – beside a field the
// app named `amboss_in`, and a field `fb` – `amboss_fb` – beside one named
// `ambossFb`, which flatc's code converts to the same `ambossFb`. Each is
// refused, naming the field to rename.
#[test]
fn a_field_taking_a_renamed_fields_name_is_refused() {
    let source = format!(
        "{EVERY_SHAPE} #[allow(non_snake_case)] pub struct Clash {{ pub r#in: Cover, pub amboss_in: u8, pub fb: u8, pub ambossFb: u8 }}"
    );
    assert_eq!(
        refused_names(&source, &view("clash", parse_quote!(Clash))),
        [
            told(
                "amboss_in",
                "is taken by the generated Dart and Swift code",
                "field `amboss_in` of `Clash` (crate::fixture:91:67)",
                &[
                    "clashes with field `in` of `Clash` (crate::fixture:91:50): flatc's Swift \
                     reader names an accessor of both `ambossIn`",
                    "clashes with field `in` of `Clash` (crate::fixture:91:50): the `.fbs` \
                     renames `in` `amboss_in`, which flatc's code names `amboss_in`, as it does \
                     `amboss_in`",
                ],
            ),
            told(
                "ambossFb",
                "is taken by the generated Dart and Swift code",
                "field `ambossFb` of `Clash` (crate::fixture:91:98)",
                &[
                    "clashes with field `fb` of `Clash` (crate::fixture:91:86): flatc's Swift \
                     reader names an accessor of both `ambossFb`",
                    "clashes with field `fb` of `Clash` (crate::fixture:91:86): the `.fbs` \
                     renames `fb` `amboss_fb`, which flatc's code names `ambossFb`, as it does \
                     `ambossFb`",
                ],
            ),
        ]
    );
}

// Scenario: the same registry and roots mapped twice, and the roots in
// another order. The `.fbs` is the same bytes each time.
#[test]
fn the_same_registry_emits_the_same_bytes() {
    let first = emit_fbs(&every_shape().types);
    let second = emit_fbs(&every_shape().types);
    assert_eq!(first, second);
    let mut roots = calls();
    let one = emit_fbs(&schema(EVERY_SHAPE, &roots).types);
    roots.models.reverse();
    roots
        .views
        .push(view_root("shelf", parse_quote!(Shelf<'a>)));
    let mut forward = roots.clone();
    forward.views.reverse();
    assert_eq!(
        emit_fbs(&schema(EVERY_SHAPE, &roots).types),
        emit_fbs(&schema(EVERY_SHAPE, &forward).types)
    );
    assert!(one.contains("union Event { Event_ShelfModel, Event_TallyModel }"));
}

// Scenario: a small schema emitted. The text is the header, the namespace,
// the enums, the structs – each after the structs it holds, as flatc takes
// a struct inside a struct only after its declaration –, the unions, then
// the tables, each group by name.
#[test]
fn the_fbs_declares_enums_then_structs_then_unions_then_tables() {
    let source = "
        pub struct Card { pub name: String, pub kind: Kind, pub face: Face, pub seen: Option<u64>, pub at: Box2 }
        pub struct Box2 { pub low: Corner, pub high: Corner }
        pub struct Corner { pub x: i16, pub y: i16 }
        pub enum Kind { Red, Black }
        pub enum Face { Number(u8), King }
    ";
    let fbs = emit_fbs(&schema(source, &view("card", parse_quote!(Card))).types);
    assert_eq!(
        fbs,
        "// Generated by Amboss from the app's Rust types: do not edit.

namespace amboss;

enum Kind : ubyte { Red, Black }

struct Corner {
  x: short;
  y: short;
}

struct Box2 {
  low: Corner;
  high: Corner;
}

union Face { Face_Number, Face_King }

table Card {
  name: string (required);
  kind: Kind;
  face: Face;
  seen: OptU64;
  at: Box2;
}

table Face_King {}

table Face_Number {
  field0: ubyte;
}

table OptU64 {
  value: ulong;
}
"
    );
}

// Scenario: a table of every kind of field, each held and each as an
// `Option`. A reference every value writes – a string, bytes, a vector, a
// set, a map, a table, a tuple, `()` – is `(required)`; a scalar, an enum,
// a union, a struct (inline: absent where a table lacks it, which the
// readers refuse where it is no `Option`) and every `Option` are not.
#[test]
fn the_fbs_marks_each_reference_every_value_writes_required() {
    let source = "
        pub struct Holder {
            pub count: u32, pub kind: Kind, pub face: Face,
            pub name: String, pub bytes: Vec<u8>, pub id: uuid::Uuid, pub names: Vec<String>,
            pub set: BTreeSet<u32>, pub map: BTreeMap<u32, String>, pub inner: Inner,
            pub pair: (u32, String), pub nothing: (),
            pub maybe_count: Option<u32>, pub maybe_face: Option<Face>,
            pub maybe_name: Option<String>, pub maybe_names: Option<Vec<String>>,
            pub maybe_inner: Option<Inner>, pub table: Named, pub maybe_table: Option<Named>,
        }
        pub struct Inner { pub value: u32 }
        pub struct Named { pub name: String }
        pub enum Kind { Red, Black }
        pub enum Face { Number(u8), King }
    ";
    let fbs = emit_fbs(&schema(source, &view("holder", parse_quote!(Holder))).types);
    for line in [
        "  name: string (required);",
        "  bytes: [ubyte] (required);",
        "  id: [ubyte] (required);",
        "  names: [string] (required);",
        "  set: [uint] (required);",
        "  map: [U32StringEntry] (required);",
        "  inner: Inner;",
        "  table: Named (required);",
        "  pair: U32StringTuple (required);",
        "  nothing: Unit (required);",
        "  count: uint;",
        "  kind: Kind;",
        "  face: Face;",
        "  maybe_count: OptU32;",
        "  maybe_face: Face;",
        "  maybe_name: string;",
        "  maybe_names: [string];",
        "  maybe_inner: Inner;",
        "  maybe_table: Named;",
        "  value: string (required);",
        "  field1: string (required);",
    ] {
        assert!(fbs.contains(line), "the schema lacks `{line}`:\n{fbs}");
    }
}

/// `flatc`, when the dev shell put it on the path; `None` – the test
/// skipped with a message – otherwise.
fn flatc() -> Option<PathBuf> {
    let found = Command::new("flatc").arg("--version").output().ok()?;
    found.status.success().then(|| PathBuf::from("flatc"))
}

// Scenario: the schema of every shape, the commands, the queries and an
// error, emitted. `flatc` 25.9.23 compiles it for Dart, Rust and Swift.
// Skipped, with a message, where `flatc` is not installed.
#[test]
fn flatc_compiles_the_emitted_schema_for_every_shell_language() {
    let Some(flatc) = flatc() else {
        eprintln!("skipped: `flatc` is not on the path (the dev shell has it)");
        return;
    };
    let generated: Vec<syn::Item> = vec![parse_quote! {
        pub enum ProcessingError { NotPersisted { error: String, url: String }, OutsideJobRun }
    }];
    let mut roots = calls();
    roots
        .views
        .push(view_root("shelf", parse_quote!(Shelf<'a>)));
    roots.views.push(ViewRoot {
        name: parse_quote!(covers),
        params: vec![
            (parse_quote!(kind), parse_quote!(Kind)),
            (parse_quote!(from), parse_quote!(Option<u32>)),
        ],
        returns: Some(parse_quote!(Vec<Cover>)),
    });
    roots.error = Some(parse_quote!(ProcessingError));
    let schema = reachable(&registry(EVERY_SHAPE), &generated, &roots).expect("it maps");
    let dir = std::env::temp_dir().join(format!("amboss_schema_flatc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a directory for the schema");
    let fbs = dir.join("app.fbs");
    std::fs::write(&fbs, emit_fbs(&schema.types)).expect("the schema is written");
    for language in ["dart", "rust", "swift"] {
        let out = dir.join(language);
        let compiled = Command::new(&flatc)
            .arg(format!("--{language}"))
            .arg("-o")
            .arg(&out)
            .arg(&fbs)
            .output()
            .expect("flatc runs");
        assert!(
            compiled.status.success(),
            "flatc --{language}: {}",
            String::from_utf8_lossy(&compiled.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(matches!(
        schema.get("ShelfModelCommand_AddBook").map(|t| &t.shape),
        Some(Shape::Table(fields)) if matches!(fields[1].flat, FlatType::Union(_))
    ));
}

// The Dart typed layer over flatc's readers.

/// The small schema the typed layer's tests read: a table, an enum, a
/// union, an optional scalar.
fn card_schema() -> Schema {
    let source = "
        pub struct Card { pub name: String, pub kind: Kind, pub face: Face, pub seen: Option<u64> }
        pub enum Kind { Red, Black }
        pub enum Face { Number(u8), King }
    ";
    schema(source, &view("card", parse_quote!(Card)))
}

/// The schema of every shape, the commands, the queries, a view with
/// arguments, an error and an open message: what the golden typed layer is
/// written from. A command takes every shape too (`ShelfModel::shelve`), so
/// the layer sends each.
fn every_root() -> Schema {
    let mut generated: Vec<syn::Item> = vec![parse_quote! {
        pub enum ProcessingError { NotPersisted { error: String, url: String }, OutsideJobRun }
    }];
    generated.extend(open_items());
    let mut roots = calls();
    roots.models[0].commands.push(CallRoot {
        name: parse_quote!(shelve),
        params: vec![
            (parse_quote!(shelf), parse_quote!(Shelf<'a>)),
            (parse_quote!(wrapped), parse_quote!(Wrapped)),
            (parse_quote!(serials), parse_quote!(HashSet<Serial>)),
            (parse_quote!(maybe_serial), parse_quote!(Option<Serial>)),
            (parse_quote!(nothing), parse_quote!(())),
        ],
        returns: None,
    });
    roots
        .views
        .push(view_root("shelf", parse_quote!(Shelf<'a>)));
    roots.views.push(ViewRoot {
        name: parse_quote!(covers),
        params: vec![
            (parse_quote!(kind), parse_quote!(Kind)),
            (parse_quote!(from), parse_quote!(Option<u32>)),
        ],
        returns: Some(parse_quote!(Vec<Cover>)),
    });
    roots.error = Some(parse_quote!(ProcessingError));
    roots.open = Some(parse_quote!(Opening));
    roots.open_views = true;
    roots.answer = Some(AnswerRoot {
        constants: Some(parse_quote!(Constants)),
    });
    reachable(&registry(EVERY_SHAPE), &generated, &roots).expect("it maps")
}

/// The golden typed layers: each schema's file under `tests/dart/`.
fn goldens() -> [(&'static str, Schema); 3] {
    [
        ("card.dart", card_schema()),
        ("every_shape.dart", every_root()),
        ("worded.dart", worded_schema()),
    ]
}

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/dart")
        .join(name)
}

fn dart(schema: &Schema) -> String {
    emit_dart(schema, "app_amboss_generated.dart").expect("the typed layer is written")
}

// Scenario: the typed layer of the small schema and of every shape, each
// against its golden file – what a shell reads, class by class. A change
// of the layer regenerates them: `cargo test -p amboss_schema --test
// schema_tests -- --ignored regenerate_dart_goldens`.
#[test]
fn the_dart_layer_is_its_golden() {
    for (name, schema) in goldens() {
        let golden = std::fs::read_to_string(golden_path(name)).unwrap_or_default();
        assert_eq!(
            dart(&schema),
            golden,
            "tests/dart/{name} differs: regenerate it with `cargo test -p amboss_schema --test \
             schema_tests -- --ignored regenerate_dart_goldens`"
        );
    }
}

#[test]
#[ignore = "rewrites tests/dart/*.dart"]
fn regenerate_dart_goldens() {
    for (name, schema) in goldens() {
        let path = golden_path(name);
        std::fs::create_dir_all(path.parent().expect("tests/dart")).expect("tests/dart");
        std::fs::write(path, dart(&schema)).expect("the golden is written");
    }
}

// Scenario: the typed layer of every shape, shape by shape: a table a
// class over flatc's reader with a `late final` field per field, a union a
// sealed class whose member this build does not know throws when read, an
// enum its values, a value this build does not know thrown when read, an
// optional scalar `int?` from its
// wrapper, a newtype an extension type, a set, a map and a tuple their Dart
// forms, the helper tables folded into them.
#[test]
fn the_dart_layer_maps_each_shape() {
    let layer = dart(&every_root());
    for line in [
        "import 'dart:core' as $core;",
        "import 'app_amboss_generated.dart' as $flat;",
        "final class Shelf {",
        "  factory Shelf($core.List<$core.int> bytes) => Shelf._($flat.Shelf(bytes));",
        "  final $flat.Shelf _flat;",
        "  late final $core.String title = _present(_flat.title, 'Shelf.title');",
        "  late final $core.int index = _flat.index;",
        "  late final $core.int? maybeCount = _opt(_flat.maybeCount, (w0) => w0.value);",
        "  late final Kind? maybeKind = _opt(_flat.maybeKind, (w0) => Kind._of(() => w0.value.value));",
        "  late final $core.String? maybeNote = _flat.maybeNote;",
        "  late final Cover? maybeCover = Cover._of(() => _flat.maybeCoverType?.value, () => _flat.maybeCover);",
        "  late final RootKey key = RootKey(PublicKey(_present(_flat.key, 'Shelf.key')));",
        "  late final $core.List<Kind> kinds = _list(_present(_flat.kinds, 'Shelf.kinds'), (l0, i1) => Kind._of(() => l0[i1].value));",
        "  late final $core.Set<RootKey> keys = _set(",
        "  late final $core.Map<$core.int, $core.String> ordered = _map(",
        "  late final (RootKey, Book) pair = _present(_opt(_flat.pair, (t0) => (",
        "sealed class Cover {",
        "        3 => Cover_Painted._(_present(table(), 'Cover') as $flat.CoverPainted),",
        "final class Cover_Painted implements Cover {",
        "        _ => throw _unknownMember('Cover'),",
        "  poem(1);",
        "        _ => throw _unknownValue('Kind'),",
        "      throw _unknownValue('Kind');",
        "extension type RootKey(PublicKey value) {}",
        "extension type PublicKey($core.List<$core.int> value) {}",
        "final class View_Covers {",
        "final class ErrorMessage {",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    for folded in [
        "OptU32",
        "CoverEntry",
        "RootKeyU32Entry",
        "RootKeyBookTuple",
        "Unit",
    ] {
        assert!(
            !layer.contains(&format!("final class {folded} ")),
            "`{folded}` is folded, no class"
        );
    }
}

// Scenario: the schema mapped twice, and with its views in another order.
// The typed layer is the same bytes each time.
#[test]
fn the_same_schema_writes_the_same_dart() {
    assert_eq!(dart(&every_root()), dart(&every_root()));
    let mut roots = calls();
    roots
        .views
        .push(view_root("shelf", parse_quote!(Shelf<'a>)));
    roots.views.push(view_root("marker", parse_quote!(Marker)));
    let mut reversed = roots.clone();
    reversed.views.reverse();
    assert_eq!(
        dart(&schema(EVERY_SHAPE, &roots)),
        dart(&schema(EVERY_SHAPE, &reversed))
    );
}

// Scenario: Dart's keywords and an enum's own members as names – a field
// `default`, the variants `Default`, `Value` and `Index`. flatc's getter is
// `$default`; the enum's values `$default`, `$value`, `$index`.
#[test]
fn keywords_and_an_enums_members_are_escaped() {
    let source = "
        pub struct Setting { pub default: u32, pub mode: Mode, pub name: String }
        pub enum Mode { Default, Value, Index, Plain }
    ";
    let layer = dart(&schema(source, &view("setting", parse_quote!(Setting))));
    for line in [
        "  late final $core.int $default = _flat.$default;",
        "  $default(0),",
        "  $value(1),",
        "  $index(2),",
        "  plain(3);",
        "        1 => Mode.$value,",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
}

// Scenario: names the layer cannot give Dart – two variants of one Dart
// name, two fields of one. Each is refused, naming it; a field flatc's
// reader would name `runtimeType` (a member of `Object`) is taken, and so
// is one it would make private (`_hidden`): the `.fbs` renames them, the
// layer calls flatc's getters of those names and names the fields with a
// `$`.
#[test]
fn names_dart_cannot_take_are_refused() {
    let taken = "
        pub struct Odd { pub runtime_type: u32, pub _hidden: u32, pub name: String }
    ";
    let layer = dart(&schema(taken, &view("odd", parse_quote!(Odd))));
    for line in [
        "  late final $core.int $runtimeType = _flat.ambossRuntimeType;",
        "  late final $core.int $_Hidden = _flat.amboss_hidden;",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    let source = "
        #[allow(non_snake_case)]
        pub struct Odd { pub tone: Tone, pub tasks_count: u32, pub tasksCount: u32, pub name: String }
        pub enum Tone { HTTP, Http }
    ";
    assert_eq!(
        refused_names(source, &view("odd", parse_quote!(Odd))),
        [
            told(
                "tasksCount",
                "is taken by the generated Dart, Kotlin and Swift code",
                "field `tasksCount` of `Odd` (crate::fixture:3:68)",
                &[
                    "clashes with field `tasks_count` of `Odd` (crate::fixture:3:46): both are \
                     named `tasksCount`",
                    "clashes with field `tasks_count` of `Odd` (crate::fixture:3:46): flatc's \
                     Swift reader names an accessor of both `tasksCount`",
                ],
            ),
            told(
                "Http",
                "is taken by the generated Dart and Swift code",
                "variant `Http` of `Tone` (crate::fixture:4:31)",
                &[
                    "clashes with variant `HTTP` of `Tone` (crate::fixture:4:25): both are named \
                     `http`",
                    "clashes with variant `HTTP` of `Tone` (crate::fixture:4:25): both are named \
                     `http` in flatc's Swift code",
                ],
            ),
        ]
    );
}

// Scenario: a union field named as a Dart keyword (`on`) – flatc's Dart
// reader would name its getter `$on` but read the member's type from
// `$onType`, which it never declares. The `.fbs` names it `amboss_on`: the
// layer reads flatc's `ambossOn` and `ambossOnType`, and names the field
// `$on`, a keyword escaped; a scalar named as a keyword (`is`) keeps its
// name in the `.fbs` and flatc's getter `$is`.
#[test]
fn a_union_field_named_as_a_dart_keyword_is_renamed_in_the_fbs() {
    let source = "
        pub struct Edit { pub on: Mark, pub is: u32 }
        pub enum Mark { Dot(u32), Dash(u32) }
    ";
    let schema = schema(source, &view("edit", parse_quote!(Edit)));
    let fbs = emit_fbs(&schema.types);
    assert!(
        fbs.contains("table Edit {\n  amboss_on: Mark;\n  is: uint;\n}"),
        "{fbs}"
    );
    let layer = dart(&schema);
    for line in [
        "  late final Mark $on = _present(Mark._of(() => _flat.ambossOnType?.value, () => \
         _flat.ambossOn), 'Edit.on');",
        "  late final $core.int $is = _flat.$is;",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
}

// Scenario: what a shell sends, from every shape: a command writes its
// `EventMessage` – its table, then the model's and the message's, each
// union member's tag its index from 1 –, a query its `QueryMessage`, a
// view's arguments its `ViewArgs_<View>`. A table is a class `<Table>T`, a
// union a sealed class whose members implement it, a newtype holding a
// table an extension type `<Newtype>T`; an enum is written by its value,
// an `Option` absent for `null`, a set and a
// map in the order they hand their elements (unsorted), a union at its
// two slots.
#[test]
fn the_dart_layer_writes_what_a_shell_sends() {
    let layer = dart(&every_root());
    for line in [
        "import 'dart:typed_data' as $typed;",
        "import 'package:flat_buffers/flat_buffers.dart' as $fb;",
        "abstract final class ShelfModelEvent {",
        "  static $typed.Uint8List addBook({required $core.String title, required CoverT cover}) {",
        "    return _message($b, $b.endTable(), 1, 1);",
        "    return _message($b, $b.endTable(), 2, 1);",
        "  static $typed.Uint8List shelve({required ShelfT shelf, required WrappedT wrapped, required $core.Set<Serial> serials, Serial? maybeSerial, required () nothing}) {",
        "    final $o1 = wrapped.value._pack($b);",
        "abstract final class TallyModelEvent {",
        "    return _message($b, $b.endTable(), 1, 2);",
        "abstract final class ShelfModelQueries {",
        "  static $typed.Uint8List countOf({required Kind kind}) {",
        "    $b.addUint8(0, kind.value);",
        "abstract final class ViewArgs {",
        "  static $typed.Uint8List covers({required Kind kind, $core.int? from}) {",
        "    $b.finish($b.endTable());",
        "sealed class CoverT {",
        "        final Cover_PaintedT v => (3, v._pack($b)),",
        "final class Cover_PaintedT implements CoverT {",
        "final class ShelfT {",
        "  final $core.Set<RootKey> keys;",
        "  final $core.Map<CoverT, $core.List<BookT>> byCover;",
        "    final $o2 = $b.writeListUint8(key.value.value);",
        "    final $u3 = CoverT._pack($b, cover);",
        "    $b.addUint8(11, $u3.$1);",
        "    $b.addOffset(12, $u3.$2);",
        "    final $o5 = _opt(maybeCount, ($v4) => _packOptU32($b, $v4));",
        "    final $u11 = _opt(maybeCover, ($v10) => CoverT._pack($b, $v10));",
        "    $b.addUint8(16, $u11?.$1);",
        "    final $o18 = $b.writeListUint32(counts);",
        "    final $o38 = _packRootKeyBookTuple($b, pair.$1, pair.$2);",
        "    $b.addUint32(9, serial.value);",
        "    $b.startTable(42);",
        "    final $o41 = _structs($b, dots, 20, 4, ($e42) => _putDot($b, $e42));",
        "    $b.addStruct(36, $b.offset);",
        "  $b.pad((-($b.offset + 20)) & 3);",
        "$core.int _packRootKeyU32Entry($fb.Builder $b, RootKey key, $core.int value) {",
        "extension type WrappedT(BookT value) {}",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    for unsorted in [
        "in byKey.entries)",
        "in byCover.entries)",
        "in ordered.entries)",
        "in keys.toList())",
        "in serials.toList())",
    ] {
        assert!(layer.contains(unsorted), "the layer lacks `{unsorted}`");
    }
    assert!(
        !layer.contains("_sorted"),
        "nothing a shell sends is sorted"
    );
    let card = dart(&card_schema());
    assert!(
        !card.contains("// What a shell sends."),
        "a schema without a call or a view's arguments sends nothing:\n{card}"
    );
}

// Scenario: names the sending side cannot take – a newtype `BookT`
// beside a table `Book` a shell sends (`BookT` the extension type and the
// class a shell builds), a command whose function is `toString` (a member
// of `Object`). Each is refused, naming it; a field `fb` is taken – the
// `.fbs` renames it for flatc's readers, which import `flat_buffers` as
// `fb`, and the layer's own prefix is `$fb`. (A table `BookT` beside
// `Book` the schema refuses already: flatc's object API takes the name.)
#[test]
fn names_the_sending_side_cannot_take_are_refused() {
    let source = "
        pub struct Book { pub title: String, pub fb: u8 }
        pub struct BookT(pub u32);
    ";
    let roots = Roots {
        models: vec![ModelRoots {
            model: parse_quote!(ShelfModel),
            commands: vec![
                CallRoot {
                    name: parse_quote!(add),
                    params: vec![
                        (parse_quote!(book), parse_quote!(Book)),
                        (parse_quote!(other), parse_quote!(BookT)),
                    ],
                    returns: None,
                },
                CallRoot {
                    name: parse_quote!(to_string),
                    params: Vec::new(),
                    returns: None,
                },
            ],
            queries: Vec::new(),
        }],
        ..Roots::default()
    };
    assert_eq!(
        refused_names(source, &roots),
        [
            told(
                "BookT",
                "is taken by the generated Dart code",
                "newtype `BookT` (crate::fixture:3:20)",
                &["the Dart typed layer sends a value as `BookT`"],
            ),
            told(
                "to_string",
                "is reserved in Dart and Kotlin",
                "command `to_string` of `ShelfModel`",
                &[
                    "every Dart object has a member `toString`",
                    "every Kotlin object has a member `toString`",
                ],
            ),
        ]
    );
}

// Scenario: the app's schema and a part of its own (the phrases'): a type
// both hold alike is held once; one both hold differently, or two whose
// readers share a name (`Face_Number` and `FaceNumber`), is refused.
#[test]
fn a_schema_merges_with_a_part() {
    let app = card_schema();
    let part = schema(
        "pub struct Note { pub kind: Kind, pub text: String } pub enum Kind { Red, Black }",
        &view("note", parse_quote!(Note)),
    );
    let merged = app.clone().merged(part).expect("the parts merge");
    let names: Vec<&str> = merged.types.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Card",
            "Face",
            "Face_King",
            "Face_Number",
            "Kind",
            "Note",
            "OptU64"
        ]
    );
    assert_eq!(merged.views.len(), 2);

    let other_kind = schema("pub enum Kind { Red }", &view("kind", parse_quote!(Kind)));
    let refused = app.clone().merged(other_kind).expect_err("two kinds");
    assert_eq!(
        refused.problems,
        ["both parts of the schema hold a type `Kind`, each its own"]
    );

    let clash = schema(
        "pub struct FaceNumber { pub n: u8 }",
        &view("face", parse_quote!(FaceNumber)),
    );
    let refused = app.merged(clash).expect_err("a clash");
    assert_eq!(
        refused.names,
        [told(
            "Number",
            "is taken by the generated Dart code",
            "variant `Number` of `Face`",
            &[
                "clashes with struct `FaceNumber`: the readers of both name a type \
                     `FaceNumber`",
            ],
        )]
    );
}

// Scenario: the codegen step writes the `.fbs` and the typed layer, which
// imports the file `flatc --dart` writes beside it; written again
// unchanged, both stay as they are.
#[test]
fn the_schemas_files_are_written() {
    let dir = std::env::temp_dir().join(format!("amboss_schema_dart_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fbs = dir.join("schema/app.fbs");
    let out = dir.join("lib/amboss");
    let files = DartFiles {
        fbs: &fbs,
        dart: &out,
    };
    let typed = write_dart(&card_schema(), &files).expect("written");
    assert_eq!(typed, out.join("app.dart"));
    assert_eq!(
        std::fs::read_to_string(&fbs).unwrap(),
        emit_fbs(&card_schema().types)
    );
    let layer = std::fs::read_to_string(&typed).unwrap();
    assert!(layer.contains("import 'app_amboss_generated.dart' as $flat;"));
    let written = std::fs::metadata(&typed).unwrap().modified().unwrap();
    write_dart(&card_schema(), &files).expect("written again");
    assert_eq!(
        std::fs::metadata(&typed).unwrap().modified().unwrap(),
        written
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The names after `prefix` in `text`, where no identifier's character
/// stands before it: an identifier each (`$` included).
fn names_after<'t>(text: &'t str, prefix: &str) -> BTreeSet<&'t str> {
    text.match_indices(prefix)
        .filter(|(at, _)| {
            !text[..*at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        })
        .filter_map(|(at, _)| {
            let rest = &text[at + prefix.len()..];
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
                .unwrap_or(rest.len());
            (end > 0).then(|| &rest[..end])
        })
        .collect()
}

// Scenario: every shape's schema compiled by `flatc` 25.9.23 for Dart.
// Each class and each getter the typed layer calls is in flatc's readers,
// written to the file the layer imports. Skipped, with a message, where
// `flatc` is not installed.
#[test]
fn the_dart_layer_calls_what_flatc_writes() {
    let Some(flatc) = flatc() else {
        eprintln!("skipped: `flatc` is not on the path (the dev shell has it)");
        return;
    };
    let schema = every_root();
    let dir = std::env::temp_dir().join(format!("amboss_schema_flatc_dart_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fbs = dir.join("app.fbs");
    let typed = write_dart(
        &schema,
        &DartFiles {
            fbs: &fbs,
            dart: &dir,
        },
    )
    .expect("written");
    let compiled = Command::new(&flatc)
        .arg("--dart")
        .arg("-o")
        .arg(&dir)
        .arg(&fbs)
        .output()
        .expect("flatc runs");
    assert!(
        compiled.status.success(),
        "flatc --dart: {}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let readers = std::fs::read_to_string(dir.join(amboss_schema::dart::flatc_dart_file("app")))
        .expect("flatc writes the file the layer imports");
    let layer = std::fs::read_to_string(typed).expect("the layer");
    for class in names_after(&layer, "$flat.") {
        assert!(
            readers.contains(&format!("class {class} ")),
            "flatc's readers lack the class `{class}`"
        );
    }
    for getter in names_after(&layer, "_flat.") {
        assert!(
            readers.contains(&format!(" get {getter} ")),
            "flatc's readers lack the getter `{getter}`"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// The Kotlin typed layer, reading the bytes itself.

/// The golden Kotlin typed layers: each schema's file under `tests/kotlin/`.
fn kotlin_goldens() -> [(&'static str, Schema); 4] {
    [
        ("card.kt", card_schema()),
        ("every_shape.kt", every_root()),
        ("worded.kt", worded_schema()),
        ("withheld.kt", withheld_schema()),
    ]
}

fn kotlin_golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/kotlin")
        .join(name)
}

fn kotlin(schema: &Schema) -> String {
    emit_kotlin(schema, "app.amboss").expect("the typed layer is written")
}

// Scenario: the Kotlin typed layer of the small schema and of every shape,
// each against its golden file – what a shell reads and sends, class by
// class. A change of the layer regenerates them: `cargo test -p
// amboss_schema --test schema_tests -- --ignored regenerate_kotlin_goldens`.
#[test]
fn the_kotlin_layer_is_its_golden() {
    for (name, schema) in kotlin_goldens() {
        let golden = std::fs::read_to_string(kotlin_golden_path(name)).unwrap_or_default();
        assert_eq!(
            kotlin(&schema),
            golden,
            "tests/kotlin/{name} differs: regenerate it with `cargo test -p amboss_schema --test \
             schema_tests -- --ignored regenerate_kotlin_goldens`"
        );
    }
}

#[test]
#[ignore = "rewrites tests/kotlin/*.kt"]
fn regenerate_kotlin_goldens() {
    for (name, schema) in kotlin_goldens() {
        let path = kotlin_golden_path(name);
        std::fs::create_dir_all(path.parent().expect("tests/kotlin")).expect("tests/kotlin");
        std::fs::write(path, kotlin(&schema)).expect("the golden is written");
    }
}

// Scenario: the Kotlin typed layer of every shape, shape by shape: a table
// a data class read whole by the layer's own `_Table`, each field at its
// voffset, an `Option`'s field `null` by default, a union a sealed
// interface read from its tag and its table, whose member this build does
// not know throws when read, an enum an enum class whose value this build
// does not know throws when read, an optional scalar `UInt?` from its
// wrapper, a newtype a value class, a vector's scalars at their positions,
// a set and a map their Kotlin forms, a reference the buffer lacks thrown
// as missing, a tuple a data class of its table; the other helper tables
// folded into the values holding them.
#[test]
fn the_kotlin_layer_maps_each_shape() {
    let layer = kotlin(&every_root());
    for line in [
        "package app.amboss",
        "data class Shelf(",
        "    val count: kotlin.UInt,",
        "    val signed: kotlin.Long,",
        "    val maybeCount: kotlin.UInt? = null,",
        "    val keys: kotlin.collections.Set<RootKey>,",
        "    val ordered: kotlin.collections.Map<kotlin.UInt, kotlin.String>,",
        "    val pair: RootKeyBookTuple,",
        "    val notes: kotlin.collections.List<kotlin.String?>,",
        "        fun fromBytes(bytes: kotlin.ByteArray): Shelf = _fromBytes(bytes, ::_readShelf)",
        "private fun _readShelf(table: _Table): Shelf =",
        "        title = _present(table.string(4), \"Shelf.title\"),",
        "        count = table.u32(8),",
        "        signed = table.i64(12),",
        "        index = table.u64(14),",
        "        ratio = table.f64(16),",
        "        open = table.bool(18),",
        "        kind = _readKind(table.u8(24).toInt()),",
        "        cover = _present(_readCover(table.union(26, 28)), \"Shelf.cover\"),",
        "        maybeCount = table.table(30)?.let { _w0 -> _w0.u32(4) },",
        "        maybeKind = table.table(32)?.let { _w0 -> _readKind(_w0.u8(4).toInt()) },",
        "        maybeNote = table.string(34),",
        "        maybeCover = _readCover(table.union(36, 38)),",
        "        key = RootKey(PublicKey(_present(table.bytes(20), \"Shelf.key\"))),",
        "        books = _present(table.vector(40), \"Shelf.books\").let { _v0 -> _v0.tables { _t1 -> \
         _readBook(_t1) } },",
        "        tags = _present(table.vector(44), \"Shelf.tags\").let { _v0 -> _v0.strings { _s1 -> \
         _s1 } },",
        "        counts = _present(table.vector(46), \"Shelf.counts\").let { _v0 -> _v0.scalars(4) { \
         _b1, _p2 -> _b1.getInt(_p2).toUInt() } },",
        "        kinds = _present(table.vector(48), \"Shelf.kinds\").let { _v0 -> _v0.scalars(1) { \
         _b1, _p2 -> _readKind(_b1.get(_p2).toUByte().toInt()) } },",
        "        notes = _present(table.vector(52), \"Shelf.notes\").let { _v0 -> _v0.tables { _e1 -> \
         _e1.string(4) } },",
        "        keys = _present(table.vector(66), \"Shelf.keys\").let { _v0 -> _setOf(_v0.tables {",
        "        ordered = _present(table.vector(68), \"Shelf.ordered\").let { _v0 -> \
         _mapOf(_v0.tables {",
        "        pair = _readRootKeyBookTuple(_present(table.table(70), \"Shelf.pair\")),",
        "data class RootKeyBookTuple(",
        "    val field0: RootKey,",
        "    val field1: Book,",
        "sealed interface Cover",
        "private fun _readCover(union: _Union?): Cover? {",
        "        3 -> _readCover_Painted(union.table)",
        "        else -> throw _unknownMember(\"Cover\", union.tag)",
        "data class Cover_Painted(",
        ") : Cover {",
        "data object Cover_Plain : Cover {",
        "data object Marker {",
        "enum class Kind(",
        "    Novel(0u),",
        "        else -> throw _unknownValue(\"Kind\", value)",
        "value class RootKey(val value: PublicKey)",
        "value class PublicKey(val value: kotlin.ByteArray)",
        "data class View_Covers(",
        "data class ErrorMessage(",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    for folded in ["OptU32", "CoverEntry", "RootKeyU32Entry", "Unit"] {
        assert!(
            !layer.contains(&format!("data class {folded}("))
                && !layer.contains(&format!("data object {folded} ")),
            "`{folded}` is folded, no class"
        );
    }
}

// Scenario: the Kotlin layer of marked types: each – the data class of a
// table and of a struct, the value class, the enum class, and the classes
// of a marked union's members, a data object among them – overrides
// `toString` with its name, a member's with the union's, and "withheld";
// all else is written as without the marks, byte for byte.
#[test]
fn the_kotlin_layer_prints_no_withheld_value() {
    let mut marked = kotlin(&withheld_schema());
    let overrides =
        |name: &str| format!("    override fun toString(): kotlin.String = \"{name}(withheld)\"\n");
    for (name, classes) in [
        ("Loan", 1),
        ("Combination", 1),
        ("CaseKey", 1),
        ("Shade", 1),
        ("Access", 3),
    ] {
        assert_eq!(marked.matches(&overrides(name)).count(), classes, "{name}");
    }
    for (body, without) in [
        // the bodies made for the override alone
        (format!(") {{\n{}}}\n", overrides("Combination")), ")\n"),
        (format!(") {{\n{}}}\n", overrides("CaseKey")), ")\n"),
        (format!("\n{}}}\n", overrides("Shade")), "}\n"),
        // the first member of a body there is anyway
        (format!("{}\n", overrides("Loan")), ""),
        (format!("{}\n", overrides("Access")), ""),
    ] {
        assert!(
            marked.contains(&body),
            "the layer lacks `{body}`:\n{marked}"
        );
        marked = marked.replace(&body, without);
    }
    assert_eq!(marked, kotlin(&unmarked_schema()));
}

// Scenario: the schema mapped twice, and with its views in another order.
// The Kotlin typed layer is the same bytes each time.
#[test]
fn the_same_schema_writes_the_same_kotlin() {
    assert_eq!(kotlin(&every_root()), kotlin(&every_root()));
    let mut roots = calls();
    roots
        .views
        .push(view_root("shelf", parse_quote!(Shelf<'a>)));
    roots.views.push(view_root("marker", parse_quote!(Marker)));
    let mut reversed = roots.clone();
    reversed.views.reverse();
    assert_eq!(
        kotlin(&schema(EVERY_SHAPE, &roots)),
        kotlin(&schema(EVERY_SHAPE, &reversed))
    );
}

// Scenario: Kotlin's keywords as names – the fields `object` and `when`, a
// table `Any` (a keyword to flatc's Kotlin namer, whose names the layer's
// types follow), a field `val` in it, a variant `Any`. The property keeps
// its name in backticks, the class takes a `_`; an enum's entry keeps its
// name.
#[test]
fn kotlin_keywords_are_escaped_in_backticks() {
    let source = "
        pub struct Setting { pub object: u32, pub when: Option<String>, pub mode: Mode, pub any: Any }
        pub struct Any { pub val: u8, pub name: String }
        pub enum Mode { Any, Plain }
    ";
    let layer = kotlin(&schema(source, &view("setting", parse_quote!(Setting))));
    for line in [
        "    val `object`: kotlin.UInt,",
        "        `object` = table.u32(4),",
        "    val `when`: kotlin.String? = null,",
        "        `when` = table.string(6),",
        "    val any: Any_,",
        "data class Any_(",
        "    val `val`: kotlin.UByte,",
        "private fun _readAny_(table: _Table): Any_ =",
        "    Any(0u),",
        "        0 -> Mode.Any",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
}

// Scenario: names the layer cannot give Kotlin – a field the layer names
// `__` (only underscores, which Kotlin reserves), two fields of one Kotlin
// name (`tasks_count`, `tasksCount`); and no package. Each is refused, naming
// it. A field the layer names `_Hidden` is taken: the layer's own names go on
// in lower case; and so is one named `When`, a keyword once its case is
// converted, in backticks. The package `amboss`, the schema's namespace, is a
// package like any other: no code of flatc's is in it.
#[test]
fn names_kotlin_cannot_take_are_refused() {
    let hidden = "
        #[allow(non_snake_case)]
        pub struct Odd { pub _hidden: u32, pub name: String, pub When: u32 }
    ";
    let layer = kotlin(&schema(hidden, &view("odd", parse_quote!(Odd))));
    for line in [
        "    val _Hidden: kotlin.UInt,",
        "        _Hidden = table.u32(4),",
        "    val `when`: kotlin.UInt,",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    let source = "
        pub struct Odd { pub held: Held }
        #[allow(non_snake_case)]
        pub struct Held { pub __: u32, pub When: u32, pub tasks_count: u32, pub tasksCount: u32 }
    ";
    assert_eq!(
        refused_names(source, &view("odd", parse_quote!(Odd))),
        [
            told(
                "__",
                "is taken by the generated Kotlin, Rust and Swift code",
                "field `__` of `Held` (crate::fixture:4:31)",
                &[
                    "its name in Kotlin, `__`, is the typed layer's own or only underscores",
                    "its name in Swift is `__`, and the Swift typed layer's own names begin with \
                     `__`",
                    "the Rust typed layer's own names begin with `__`",
                ],
            ),
            told(
                "tasksCount",
                "is taken by the generated Dart, Kotlin and Swift code",
                "field `tasksCount` of `Held` (crate::fixture:4:81)",
                &[
                    "clashes with field `tasks_count` of `Held` (crate::fixture:4:59): both are \
                     named `tasksCount`",
                    "clashes with field `tasks_count` of `Held` (crate::fixture:4:59): flatc's \
                     Dart reader gives both a getter `tasksCount`",
                    "clashes with field `tasks_count` of `Held` (crate::fixture:4:59): flatc's \
                     Swift struct names an accessor of both `tasksCount`",
                ],
            ),
        ]
    );
    let card = card_schema();
    assert!(emit_kotlin(&card, "amboss").is_ok());
    let refused = emit_kotlin(&card, "app.when.x").expect_err("no package");
    assert_eq!(
        refused.problems,
        ["`app.when.x` is no Kotlin package to write the typed layer into"]
    );
}

// Scenario: what a shell sends, from every shape: a command writes its
// `EventMessage` – its table, then the model's and the message's, each
// union member's tag its index from 1 –, a query its `QueryMessage`, a
// view's arguments its `ViewArgs_<View>`, each from the classes the layer
// reads. An enum is written by its value, an unsigned scalar as the signed
// type of its width, an `Option` absent for `null`, a set and a map in the
// order they hand their elements (unsorted), a union at its two slots.
#[test]
fn the_kotlin_layer_writes_what_a_shell_sends() {
    let layer = kotlin(&every_root());
    for line in [
        "object ShelfModelEvent {",
        "    fun addBook(title: kotlin.String, cover: Cover): kotlin.ByteArray {",
        "        return _message(_b, _b.endTable(), 1, 1)",
        "        return _message(_b, _b.endTable(), 2, 1)",
        "    fun shelve(shelf: Shelf, wrapped: Wrapped, serials: kotlin.collections.Set<Serial>, \
         maybeSerial: Serial? = null, nothing: kotlin.Unit): kotlin.ByteArray {",
        "        val _o1 = _packBook(_b, wrapped.value)",
        "object TallyModelEvent {",
        "    fun count(by: kotlin.UInt? = null): kotlin.ByteArray {",
        "        return _message(_b, _b.endTable(), 1, 2)",
        "object ShelfModelQueries {",
        "    fun countOf(kind: Kind): kotlin.ByteArray {",
        "        _b.addByte(0, kind.value.toByte(), 0)",
        "object ViewArgs {",
        "    fun covers(kind: Kind, from: kotlin.UInt? = null): kotlin.ByteArray {",
        "        _b.finish(_b.endTable())",
        "        is Cover_Painted -> kotlin.Pair(3, _packCover_Painted(_b, value))",
        "private fun _packShelf(",
        "    val _o2 = _b.createByteVector(value.key.value.value)",
        "    val _u3 = _packCover(_b, value.cover)",
        "    _b.addByte(11, _u3.first.toByte(), 0)",
        "    _b.addOffset(12, _u3.second, 0)",
        "    val _o5 = value.maybeCount?.let { _v4 -> _packOptU32(_b, _v4) }",
        "    if (_o5 != null) _b.addOffset(13, _o5, 0)",
        "    if (_u11 != null) { _b.addByte(16, _u11.first.toByte(), 0); _b.addOffset(17, _u11.second, 0) }",
        "    val _o18 = _scalars(_b, 4, value.counts) { _e19 -> _b.addInt(_e19.toInt()) }",
        "    val _o38 = _packRootKeyBookTuple(_b, value.pair.field0, value.pair.field1)",
        "    _b.addLong(3, value.big.toLong(), 0)",
        "    _b.addLong(4, value.signed, 0)",
        "    _b.addInt(9, value.serial.value.toInt(), 0)",
        "    _b.startTable(42)",
        "    val _o41 = _structs(_b, 20, 4, value.dots) { _e42 -> _putDot(_b, _e42) }",
        "    _b.addStruct(36, _putPoint(_b, value.point), 0)",
        "    _b.prep(4, 20)",
        "private fun _packRootKeyU32Entry(",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    for unsorted in [
        "_tables(_b, value.byKey.entries.toList())",
        "_tables(_b, value.byCover.entries.toList())",
        "_tables(_b, value.ordered.entries.toList())",
        "_tables(_b, value.keys.toList())",
        "_scalars(_b, 4, serials.toList())",
    ] {
        assert!(layer.contains(unsorted), "the layer lacks `{unsorted}`");
    }
    assert!(
        !layer.contains("_sorted"),
        "nothing a shell sends is sorted"
    );
    let card = kotlin(&card_schema());
    assert!(
        !card.contains("// What a shell sends."),
        "a schema without a call or a view's arguments sends nothing:\n{card}"
    );
}

// Scenario: what the Kotlin layer cannot send – a command whose function
// is `toString` (a member of `Any`), a type named as the object of a
// model's events. Each is refused, naming it.
#[test]
fn what_the_kotlin_layer_cannot_take_is_refused() {
    let source = "
        pub struct ShelfModelEvent { pub title: String }
    ";
    let roots = Roots {
        models: vec![ModelRoots {
            model: parse_quote!(ShelfModel),
            commands: vec![
                CallRoot {
                    name: parse_quote!(add),
                    params: vec![(parse_quote!(book), parse_quote!(ShelfModelEvent))],
                    returns: None,
                },
                CallRoot {
                    name: parse_quote!(to_string),
                    params: Vec::new(),
                    returns: None,
                },
            ],
            queries: Vec::new(),
        }],
        ..Roots::default()
    };
    assert_eq!(
        refused_names(source, &roots),
        [
            told(
                "ShelfModelEvent",
                "is taken by the generated Dart, Kotlin and Swift code",
                "struct `ShelfModelEvent` (crate::fixture:2:20)",
                &[
                    "the Dart typed layer sends a value as `ShelfModelEvent`",
                    "the Kotlin typed layer sends through `ShelfModelEvent`",
                    "the Swift typed layer declares `ShelfModelEvent` for what a shell sends",
                ],
            ),
            told(
                "to_string",
                "is reserved in Dart and Kotlin",
                "command `to_string` of `ShelfModel`",
                &[
                    "every Dart object has a member `toString`",
                    "every Kotlin object has a member `toString`",
                ],
            ),
        ]
    );
}

// Scenario: an `Option` of a vector, of bytes, of a set and of a map, and
// tuples of one, two and four, as Dart and Swift take them: the `Option`
// `null` where the buffer lacks the vector – the layer's `_Table` tells
// an absent vector from an empty one –, each tuple a data class of its
// table, read and sent through its items `field0`, `field1`, ….
#[test]
fn the_kotlin_layer_takes_an_option_of_a_vector_and_a_tuple_of_any_size() {
    let roots = Roots {
        models: vec![ModelRoots {
            model: parse_quote!(OddModel),
            commands: vec![CallRoot {
                name: parse_quote!(add),
                params: vec![
                    (parse_quote!(tags), parse_quote!(Option<Vec<u32>>)),
                    (parse_quote!(blob), parse_quote!(Option<Vec<u8>>)),
                    (parse_quote!(set), parse_quote!(Option<BTreeSet<u32>>)),
                    (
                        parse_quote!(map),
                        parse_quote!(Option<BTreeMap<u32, String>>),
                    ),
                    (parse_quote!(one), parse_quote!((u8,))),
                    (parse_quote!(two), parse_quote!((u8, u16))),
                    (parse_quote!(four), parse_quote!((u8, String, u8, Vec<u32>))),
                ],
                returns: None,
            }],
            queries: Vec::new(),
        }],
        ..Roots::default()
    };
    let layer = kotlin(&schema("", &roots));
    for line in [
        "    val tags: kotlin.collections.List<kotlin.UInt>? = null,",
        "    val blob: kotlin.ByteArray? = null,",
        "    val set: kotlin.collections.Set<kotlin.UInt>? = null,",
        "    val map: kotlin.collections.Map<kotlin.UInt, kotlin.String>? = null,",
        "    val one: U8Tuple,",
        "    val two: U8U16Tuple,",
        "    val four: U8StringU8U32ListTuple,",
        "        tags = table.vector(4)?.let { _v0 -> _v0.scalars(4) { _b1, _p2 -> \
         _b1.getInt(_p2).toUInt() } },",
        "        blob = table.bytes(6),",
        "        set = table.vector(8)?.let { _v0 -> _setOf(_v0.scalars(4) { _b1, _p2 -> \
         _b1.getInt(_p2).toUInt() }) },",
        "        map = table.vector(10)?.let { _v0 -> _mapOf(_v0.tables {",
        "data class U8StringU8U32ListTuple(",
        "    val field3: kotlin.collections.List<kotlin.UInt>,",
        "        field3 = _present(table.vector(10), \"U8StringU8U32ListTuple.field3\").let {",
        "        one = _readU8Tuple(_present(table.table(12), \"OddModelCommand_Add.one\")),",
        "        val _o1 = tags?.let { _v0 -> _scalars(_b, 4, _v0) { _e2 -> _b.addInt(_e2.toInt()) } }",
        "_packU8StringU8U32ListTuple(_b, four.field0, four.field1, four.field2, four.field3)",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
}

// Scenario: the codegen step writes the `.fbs` and the Kotlin typed layer
// into its package's folder – the one Kotlin file the shell compiles, no
// flatc –; written again unchanged, both stay as they are.
#[test]
fn the_schemas_kotlin_files_are_written() {
    let dir = std::env::temp_dir().join(format!("amboss_schema_kotlin_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fbs = dir.join("schema/app.fbs");
    let out = dir.join("src/main/kotlin");
    let files = KotlinFiles {
        fbs: &fbs,
        kotlin: &out,
        package: "app.amboss",
    };
    let typed = write_kotlin(&card_schema(), &files).expect("written");
    assert_eq!(typed, out.join("app/amboss/app.kt"));
    assert_eq!(
        std::fs::read_to_string(&fbs).unwrap(),
        emit_fbs(&card_schema().types)
    );
    let layer = std::fs::read_to_string(&typed).unwrap();
    assert!(layer.contains("package app.amboss\n"));
    let written = std::fs::metadata(&typed).unwrap().modified().unwrap();
    write_kotlin(&card_schema(), &files).expect("written again");
    assert_eq!(
        std::fs::metadata(&typed).unwrap().modified().unwrap(),
        written
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// The Swift typed layer beside flatc's code.

/// The golden Swift typed layers: each schema's file under `tests/swift/`.
fn swift_goldens() -> [(&'static str, Schema); 4] {
    [
        ("card.swift", card_schema()),
        ("every_shape.swift", every_root()),
        ("worded.swift", worded_schema()),
        ("withheld.swift", withheld_schema()),
    ]
}

fn swift_golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/swift")
        .join(name)
}

fn swift(schema: &Schema) -> String {
    emit_swift(schema, "app_generated.swift").expect("the typed layer is written")
}

// Scenario: the Swift typed layer of the small schema and of every shape,
// each against its golden file – what a shell reads and sends, type by
// type. A change of the layer regenerates them: `cargo test -p
// amboss_schema --test schema_tests -- --ignored regenerate_swift_goldens`.
#[test]
fn the_swift_layer_is_its_golden() {
    for (name, schema) in swift_goldens() {
        let golden = std::fs::read_to_string(swift_golden_path(name)).unwrap_or_default();
        assert_eq!(
            swift(&schema),
            golden,
            "tests/swift/{name} differs: regenerate it with `cargo test -p amboss_schema --test \
             schema_tests -- --ignored regenerate_swift_goldens`"
        );
    }
}

#[test]
#[ignore = "rewrites tests/swift/*.swift"]
fn regenerate_swift_goldens() {
    for (name, schema) in swift_goldens() {
        let path = swift_golden_path(name);
        std::fs::create_dir_all(path.parent().expect("tests/swift")).expect("tests/swift");
        std::fs::write(path, swift(&schema)).expect("the golden is written");
    }
}

// Scenario: the Swift typed layer of every shape, shape by shape: a table a
// struct read whole – each field a `let`, flatc's verifier checking the
// buffer first –, an `Option`'s field `nil` by default, a union an enum
// with associated values whose member this build does not know throws when
// read, an enum a Swift enum of its raw values whose value this build does
// not know throws when read, an optional scalar `UInt32?` from its
// wrapper, a newtype a `RawRepresentable` struct, a set, a map and a tuple
// their Swift forms (a tuple a struct of `field0`, `field1`: Swift's tuples
// are not `Hashable`), the helper tables folded into them.
#[test]
fn the_swift_layer_maps_each_shape() {
    let layer = swift(&every_root());
    for line in [
        "// The typed layer beside flatc's code (app_generated.swift), in its module.",
        "import FlatBuffers",
        "public struct Shelf: Swift.Sendable, Swift.Hashable {",
        "  public let count: Swift.UInt32",
        "  public let signed: Swift.Int64",
        "  public let maybeCount: Swift.UInt32?",
        "  public let keys: Swift.Set<RootKey>",
        "  public let ordered: [Swift.UInt32: Swift.String]",
        "  public let pair: RootKeyBookTuple",
        "  public let notes: [Swift.String?]",
        "  public let `open`: Swift.Bool",
        "maybeCount: Swift.UInt32? = nil, maybeKind: Kind? = nil,",
        "    try self.init(_read: _root(buffer, amboss_Shelf.self))",
        "    self.title = try _present(__t.string(4, \"Shelf.title\"), \"Shelf.title\")",
        "    self.count = __t.scalar(8, Swift.UInt32(0))",
        "    self.`open` = __t.scalar(18, Swift.UInt8(0)) != 0",
        "    self.key = try RootKey(rawValue: PublicKey(rawValue: _present(__t.scalars(20, \
         Swift.UInt8.self), \"Shelf.key\")))",
        "    self.kind = try _known(Kind.self, __t.scalar(24, Swift.UInt8(0)), \"Shelf.kind\")",
        "    self.maybeCount = __t.table(30).map({ (__w0: _Table) -> Swift.UInt32 in \
         __w0.scalar(4, Swift.UInt32(0)) })",
        "    self.maybeCover = try Cover._read(__t.scalar(36, Swift.UInt8(0)), __t.table(38), \
         \"Shelf.maybe_cover\")",
        "    self.keys = try Swift.Set<RootKey>(",
        "    self.ordered = try Swift.Dictionary(",
        "    self.pair = try RootKeyBookTuple(_read: _present(__t.table(70), \"Shelf.pair\"))",
        "public enum Cover: Swift.Sendable, Swift.Hashable {",
        "  case plain",
        "  case printed(Swift.String)",
        "  case painted(by: Swift.String, year: Swift.UInt16)",
        "      throw AmbossReadError.unknown(at: \"Cover\", value: Swift.Int(__tag))",
        "public enum Kind: Swift.UInt8, Swift.Sendable, Swift.Hashable {",
        "  case novel = 0",
        "public struct RootKeyBookTuple: Swift.Sendable, Swift.Hashable {",
        "  public let field0: RootKey",
        "public struct Point: Swift.Sendable, Swift.Hashable {",
        "public struct Marker: Swift.Sendable, Swift.Hashable {",
        "public struct Unit: Swift.Sendable, Swift.Hashable {",
        "public struct RootKey: Swift.RawRepresentable, Swift.Sendable, Swift.Hashable {",
        "  public let rawValue: PublicKey",
        "public struct PublicKey: Swift.RawRepresentable, Swift.Sendable, Swift.Hashable {",
        "  public let rawValue: [Swift.UInt8]",
        "public struct View_Covers: Swift.Sendable, Swift.Hashable {",
        "public struct ErrorMessage: Swift.Sendable, Swift.Hashable {",
        "public enum ProcessingError: Swift.Sendable, Swift.Hashable {",
        "  case notPersisted(error: Swift.String, url: Swift.String)",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    for folded in [
        "OptU32",
        "CoverEntry",
        "RootKeyU32Entry",
        "Cover_Painted",
        "Cover_Plain",
    ] {
        assert!(
            !layer.contains(&format!("public struct {folded}:")),
            "`{folded}` is folded, no struct"
        );
    }
}

// Scenario: the Swift layer of marked types: each – the newtype too – has
// an extension that describes, debug-describes and mirrors it as its name
// and "withheld", without children; all else is written as without the
// marks, byte for byte.
#[test]
fn the_swift_layer_prints_no_withheld_value() {
    let mut marked = swift(&withheld_schema());
    for name in ["Access", "CaseKey", "Combination", "Loan", "Shade"] {
        let extension = format!(
            "\n/// Its values are withheld: printed, dumped and mirrored it is its name.\n\
             extension {name}: Swift.CustomStringConvertible, Swift.CustomDebugStringConvertible,\n  \
             Swift.CustomReflectable\n\
             {{\n  \
             public var description: Swift.String {{ \"{name}(withheld)\" }}\n  \
             public var debugDescription: Swift.String {{ \"{name}(withheld)\" }}\n  \
             public var customMirror: Swift.Mirror {{ Swift.Mirror(self, children: [:]) }}\n\
             }}\n"
        );
        assert_eq!(marked.matches(&extension).count(), 1, "{name}'s extension");
        marked = marked.replace(&extension, "");
    }
    assert_eq!(marked, swift(&unmarked_schema()));
}

// Scenario: a withheld type whose field or case is named, in Swift, as a
// member that withholds it: refused, naming it; a type that is not marked
// may name one so.
#[test]
fn a_withheld_types_name_for_what_withholds_it_in_swift_is_refused() {
    let source = "
        pub struct Odd { pub book: Book, pub dot: Dot, pub tone: Tone, pub shape: Shape, pub free: Free }
        #[amboss::withheld]
        pub struct Book { pub description: String, pub title: String }
        #[amboss::withheld]
        pub struct Dot { pub debug_description: u32 }
        #[amboss::withheld]
        pub enum Tone { Description, High }
        #[amboss::withheld]
        pub enum Shape { CustomMirror { of: String }, Plain }
        pub struct Free { pub description: String }
    ";
    assert_eq!(
        refused_names(source, &view("odd", parse_quote!(Odd))),
        [
            told(
                "description",
                "is taken by the generated Swift code",
                "field `description` of `Book` (crate::fixture:4:31)",
                &[
                    "what withholds the type's values (`#[amboss::withheld]`) is named \
                     `description`",
                ],
            ),
            told(
                "debug_description",
                "is taken by the generated Swift code",
                "field `debug_description` of `Dot` (crate::fixture:6:30)",
                &[
                    "what withholds the type's values (`#[amboss::withheld]`) is named \
                     `debugDescription`",
                ],
            ),
            told(
                "Description",
                "is taken by the generated Swift code",
                "variant `Description` of `Tone` (crate::fixture:8:25)",
                &[
                    "what withholds the type's values (`#[amboss::withheld]`) is named \
                     `description`",
                ],
            ),
            told(
                "CustomMirror",
                "is taken by the generated Swift code",
                "variant `CustomMirror` of `Shape` (crate::fixture:10:26)",
                &[
                    "what withholds the type's values (`#[amboss::withheld]`) is named \
                     `customMirror`",
                ],
            ),
        ]
    );
}

// Scenario: the schema mapped twice, and with its views in another order.
// The Swift typed layer is the same bytes each time.
#[test]
fn the_same_schema_writes_the_same_swift() {
    assert_eq!(swift(&every_root()), swift(&every_root()));
    let mut roots = calls();
    roots
        .views
        .push(view_root("shelf", parse_quote!(Shelf<'a>)));
    roots.views.push(view_root("marker", parse_quote!(Marker)));
    let mut reversed = roots.clone();
    reversed.views.reverse();
    assert_eq!(
        swift(&schema(EVERY_SHAPE, &roots)),
        swift(&schema(EVERY_SHAPE, &reversed))
    );
}

// Scenario: Swift's keywords as names – the fields `default`, `init` and
// `none` (a keyword to flatc's Swift namer, `none_` there, none to Swift),
// the variants `Default` and `Plain`. The layer's names take backticks
// where Swift reserves the word.
#[test]
fn swift_keywords_are_escaped_in_backticks() {
    let source = "
        pub struct Setting { pub default: u32, pub init: Option<String>, pub none: u8, pub mode: Mode }
        pub enum Mode { Default, Plain }
    ";
    let layer = swift(&schema(source, &view("setting", parse_quote!(Setting))));
    for line in [
        "  public let `default`: Swift.UInt32",
        "    self.`default` = __t.scalar(4, Swift.UInt32(0))",
        "  public let `init`: Swift.String?",
        "    self.`init` = try __t.string(6, \"Setting.init\")",
        "  public let none: Swift.UInt8",
        "  case `default` = 0",
        "  case plain = 1",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
}

// Scenario: names the Swift layer cannot give – a type named as the module
// `FlatBuffers` the layer names types by, one as a FlatBuffers type flatc's
// code names bare (`Table`), one as the layer's error, one starting with
// `_` (the layer's own); a field whose flatc accessor another
// field's derived one takes (`title`'s `titleSegmentArray`), two fields of
// one Swift name, two variants of one Swift case. Each is refused, naming
// it.
#[test]
fn names_swift_cannot_take_are_refused() {
    let source = "
        pub struct FlatBuffers { pub table: Table, pub error: AmbossReadError, pub hidden: _Hidden }
        pub struct Table { pub title: String, pub title_segment_array: u32, pub tasks_count: u32, pub tasksCount: u32 }
        pub struct AmbossReadError { pub tone: Tone }
        pub enum _Hidden { At, Of }
        pub enum Tone { HTTP, Http }
    ";
    assert_eq!(
        refused_names(source, &view("odd", parse_quote!(FlatBuffers))),
        [
            told(
                "FlatBuffers",
                "is taken by the generated Swift code",
                "struct `FlatBuffers` (crate::fixture:2:20)",
                &["the Swift typed layer names types by the module `FlatBuffers`"],
            ),
            told(
                "Table",
                "is taken by the generated Swift code",
                "struct `Table` (crate::fixture:3:20)",
                &[
                    "flatc's Swift code names Swift's or FlatBuffers' `Table`, which the type \
                     would hide",
                ],
            ),
            told(
                "title_segment_array",
                "is taken by the generated Swift code",
                "field `title_segment_array` of `Table` (crate::fixture:3:51)",
                &[
                    "clashes with field `title` of `Table` (crate::fixture:3:32): flatc's Swift \
                     reader names an accessor of both `titleSegmentArray`",
                ],
            ),
            told(
                "tasksCount",
                "is taken by the generated Dart, Kotlin and Swift code",
                "field `tasksCount` of `Table` (crate::fixture:3:103)",
                &[
                    "clashes with field `tasks_count` of `Table` (crate::fixture:3:81): both are \
                     named `tasksCount`",
                    "clashes with field `tasks_count` of `Table` (crate::fixture:3:81): flatc's \
                     Swift reader names an accessor of both `tasksCount`",
                ],
            ),
            told(
                "AmbossReadError",
                "is taken by the generated Swift code",
                "struct `AmbossReadError` (crate::fixture:4:20)",
                &["the Swift typed layer's error is named so"],
            ),
            told(
                "_Hidden",
                "is taken by the generated Kotlin and Swift code",
                "enum `_Hidden` (crate::fixture:5:18)",
                &[
                    "the Kotlin typed layer's own names begin with `_`",
                    "the Swift typed layer's own names begin with `_`",
                ],
            ),
            told(
                "Http",
                "is taken by the generated Dart and Swift code",
                "variant `Http` of `Tone` (crate::fixture:6:31)",
                &[
                    "clashes with variant `HTTP` of `Tone` (crate::fixture:6:25): both are named \
                     `http`",
                    "clashes with variant `HTTP` of `Tone` (crate::fixture:6:25): both are named \
                     `http` in flatc's Swift code",
                ],
            ),
        ]
    );
}

// Scenario: union fields named as keywords flatc's Swift code escapes
// (`is`, `left`) – flatc would name an offset `is_` and its type's
// `isType`, but its verifier visit the type at `is_Type`, which it never
// declares. The `.fbs` names them `amboss_is` and `amboss_left`, as it
// names a union named as a Dart keyword only (`on`); a scalar named as such
// a keyword (`class`) keeps its name. The layer names each field as the
// app does – a keyword in backticks – and reads it at its voffset.
#[test]
fn a_union_field_named_as_a_swift_keyword_is_renamed_in_the_fbs() {
    let source = "
        pub struct Edit { pub is: Mark, pub left: Mark, pub on: Mark, pub class: u32 }
        pub enum Mark { Dot(u32), Dash(u32) }
    ";
    let schema = schema(source, &view("edit", parse_quote!(Edit)));
    let fbs = emit_fbs(&schema.types);
    assert!(
        fbs.contains(
            "table Edit {\n  amboss_is: Mark;\n  amboss_left: Mark;\n  amboss_on: Mark;\n  \
             class: uint;\n}"
        ),
        "{fbs}"
    );
    let layer = swift(&schema);
    for line in [
        "  public let `is`: Mark\n",
        "  public let left: Mark\n",
        "  public let on: Mark\n",
        "  public let `class`: Swift.UInt32\n",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    assert!(!layer.contains("amboss_is"), "{layer}");
}

// Scenario: a struct holding itself by value – through an `Option` of a
// `Box` – is refused: a Swift struct cannot; a union holding itself is an
// `indirect` enum.
#[test]
fn what_holds_itself_by_value_is_refused_or_indirect() {
    let source = "
        pub struct Node { pub value: u32, pub next: Option<Box<Node>> }
    ";
    let refused = emit_swift(
        &schema(source, &view("node", parse_quote!(Node))),
        "app_generated.swift",
    )
    .expect_err("refused");
    assert_eq!(
        refused.problems,
        [
            "`Node` holds itself by value (through an `Option`, a `Box` or a newtype): a Swift \
             struct cannot; hold it in a `Vec` or a data enum"
        ]
    );
    let source = "
        pub enum Expr { Number(u32), Negated(Box<Expr>), Sum { first: Box<Expr>, second: Box<Expr> } }
    ";
    let layer = swift(&schema(source, &view("expr", parse_quote!(Expr))));
    for line in [
        "public indirect enum Expr: Swift.Sendable, Swift.Hashable {",
        "  case negated(Expr)",
        "  case sum(first: Expr, second: Expr)",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
}

// Scenario: what a shell sends, from every shape: a command writes its
// `EventMessage` – its table, then the model's and the message's, each
// union member's tag its index from 1 –, a query its `QueryMessage`, a
// view's arguments its `ViewArgs_<View>`, each from the types the layer
// reads, with `FlatBufferBuilder`. A scalar is always written, as the Rust
// writer writes it; an enum by its raw value, an `Option` absent for `nil`,
// a set and a map in the order they hand their elements (unsorted), a union
// at its two slots.
#[test]
fn the_swift_layer_writes_what_a_shell_sends() {
    let layer = swift(&every_root());
    for line in [
        "public enum ShelfModelEvent {",
        "  public static func addBook(title: Swift.String, cover: Cover) -> [Swift.UInt8] {",
        "    return _message(&__b, __r3, 1, 1)",
        "    return _message(&__b, __r1, 2, 1)",
        "  public static func shelve(shelf: Shelf, wrapped: Wrapped, serials: Swift.Set<Serial>, \
         maybeSerial: Serial? = nil, nothing: Unit) -> [Swift.UInt8] {",
        "    let __o1 = wrapped.rawValue._pack(&__b)",
        "public enum TallyModelEvent {",
        "  public static func count(by: Swift.UInt32? = nil) -> [Swift.UInt8] {",
        "public enum ShelfModelQueries {",
        "  public static func countOf(kind: Kind) -> [Swift.UInt8] {",
        "public enum ViewArgs {",
        "  public static func covers(kind: Kind, from: Swift.UInt32? = nil) -> [Swift.UInt8] {",
        "    __b.finish(offset: __r",
        "      return (tag: 3, offset: __r2)",
        "    let __o2 = __b.createVector(self.key.rawValue.rawValue)",
        "    let __u3 = self.cover._pack(&__b)",
        "    __b.add(element: __u3.tag, at: 26)",
        "    __b.add(offset: __u3.offset, at: 28)",
        "    if let __v4 = self.maybeCount {",
        "      __o5 = _packOptU32(&__b, __v4)",
        "    __b.add(element: __u11?.tag, at: 36)",
        "    __b.add(offset: __u11?.offset ?? FlatBuffers.Offset(), at: 38)",
        "    let __o19 = __b.createVector(self.counts)",
        "    let __o20 = __b.createVector(self.kinds.map({ $0.rawValue }))",
        "    __b.add(element: self.big, at: 10)",
        "    __b.add(element: self.serial.rawValue, at: 22)",
        "    __b.add(element: self.kind.rawValue, at: 24)",
        "    let __s57 = __b.startTable(with: 42)",
        "    let __o50 = _structs(&__b, __l51, 20, 4)",
        "    __b.create(struct: self.point.__flat, position: 76)",
        "fileprivate func _packRootKeyU32Entry(",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    for unsorted in [
        ") in self.byKey {",
        ") in self.byCover {",
        ") in self.ordered {",
        " = Swift.Array(self.keys)",
        " = Swift.Array(serials)",
    ] {
        assert!(layer.contains(unsorted), "the layer lacks `{unsorted}`");
    }
    assert!(
        !layer.contains("_sorted"),
        "nothing a shell sends is sorted"
    );
    let card = swift(&card_schema());
    assert!(
        !card.contains("// What a shell sends."),
        "a schema without a call or a view's arguments sends nothing:\n{card}"
    );
}

// Scenario: a struct holding an array (`Dot.tilt: [u16; 2]`): flatc's
// struct holds exactly two values, inline. The Swift struct's `init`
// throws `AmbossValueError.wrongLength` for another length, so no value of
// another length exists to be written – the writer indexes the array with
// no check and no trap. A struct without an array keeps a plain `init`,
// and a layer whose structs hold none declares no `AmbossValueError`.
#[test]
fn the_swift_layer_refuses_an_array_of_another_length_where_the_struct_is_made() {
    let layer = swift(&every_root());
    for line in [
        "public enum AmbossValueError: Swift.Error, Swift.Sendable, Swift.Hashable {",
        "  case wrongLength(at: Swift.String, expected: Swift.Int, found: Swift.Int)",
        "  public init(x: Swift.Float, y: Swift.Float, pressure: Swift.Float, tool: Tool, \
         tilt: [Swift.UInt16]) throws {",
        "    guard tilt.count == 2 else {",
        "      throw AmbossValueError.wrongLength(at: \"Dot.tilt\", expected: 2, found: tilt.count)",
        "  public init(at: Dot, weight: Weight, pinned: Swift.Bool, ends: [Dot]) throws {",
        "    return amboss_Dot(x: self.x, y: self.y, pressure: self.pressure, tool: \
         self.tool.__flat, tilt0: self.tilt[0], tilt1: self.tilt[1])",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    assert!(
        !layer.contains("precondition"),
        "the writer traps:\n{layer}"
    );
    assert!(layer.contains("  public init(field0: Swift.Int32, field1: Swift.Int32) {"));
    assert!(!swift(&card_schema()).contains("AmbossValueError"));
}

// Scenario: the codegen step writes the `.fbs` and the Swift typed layer
// into the module's folder, beside which `flatc --swift` writes its code;
// written again unchanged, both stay as they are.
#[test]
fn the_schemas_swift_files_are_written() {
    let dir = std::env::temp_dir().join(format!("amboss_schema_swift_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fbs = dir.join("schema/app.fbs");
    let out = dir.join("Sources/App");
    let files = SwiftFiles {
        fbs: &fbs,
        swift: &out,
    };
    let typed = write_swift(&card_schema(), &files).expect("written");
    assert_eq!(typed, out.join("app.swift"));
    assert_eq!(
        std::fs::read_to_string(&fbs).unwrap(),
        emit_fbs(&card_schema().types)
    );
    let layer = std::fs::read_to_string(&typed).unwrap();
    assert!(layer.contains("(app_generated.swift)"), "{layer}");
    let written = std::fs::metadata(&typed).unwrap().modified().unwrap();
    write_swift(&card_schema(), &files).expect("written again");
    assert_eq!(
        std::fs::metadata(&typed).unwrap().modified().unwrap(),
        written
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// Scenario: every shape's schema compiled by `flatc` 25.9.23 for Swift.
// Each of flatc's structs the typed layer verifies a buffer with
// (`amboss_<Table>`) is a `FlatBufferObject` and `Verifiable` in the file
// flatc writes, the one the layer's header names. Skipped, with a message,
// where `flatc` is not installed.
#[test]
fn the_swift_layer_calls_what_flatc_writes() {
    let Some(flatc) = flatc() else {
        eprintln!("skipped: `flatc` is not on the path (the dev shell has it)");
        return;
    };
    let schema = every_root();
    let dir =
        std::env::temp_dir().join(format!("amboss_schema_flatc_swift_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fbs = dir.join("app.fbs");
    let typed = write_swift(
        &schema,
        &SwiftFiles {
            fbs: &fbs,
            swift: &dir,
        },
    )
    .expect("written");
    let compiled = Command::new(&flatc)
        .arg("--swift")
        .arg("-o")
        .arg(&dir)
        .arg(&fbs)
        .output()
        .expect("flatc runs");
    assert!(
        compiled.status.success(),
        "flatc --swift: {}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let layer = std::fs::read_to_string(typed).expect("the layer");
    let file = dir.join(amboss_schema::swift::flatc_swift_file("app"));
    let code = std::fs::read_to_string(&file)
        .unwrap_or_else(|_| panic!("flatc writes no `{}`", file.display()));
    assert!(
        layer.contains(&format!(
            "({})",
            amboss_schema::swift::flatc_swift_file("app")
        )),
        "the layer's header names flatc's file"
    );
    // A label of flatc's struct `init` – a field the `.fbs` renamed,
    // `amboss__hidden_0` is `amboss_hidden0` – is no type.
    let verified: BTreeSet<&str> = names_after(&layer, "amboss_")
        .into_iter()
        .filter(|name| !layer.contains(&format!("amboss_{name}: ")))
        .collect();
    assert!(
        !verified.is_empty(),
        "the layer verifies with flatc's structs"
    );
    for name in verified {
        // A table's reader, a struct's value (written inline) or an enum
        // a struct holds, as the schema has it.
        let declared = match schema.get(name).map(|crossing| &crossing.shape) {
            Some(Shape::Struct(_)) => {
                format!("public struct amboss_{name}: NativeStruct, Verifiable")
            }
            Some(Shape::Enum { .. }) => format!("public enum amboss_{name}: "),
            _ => format!("public struct amboss_{name}: FlatBufferObject, Verifiable"),
        };
        assert!(code.contains(&declared), "flatc's code lacks `{declared}`");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// The Rust typed layer over Amboss's checked reader.

fn rust_goldens() -> [(&'static str, Schema); 4] {
    [
        ("card.rs", card_schema()),
        ("every_shape.rs", every_root()),
        ("worded.rs", worded_schema()),
        ("withheld.rs", withheld_schema()),
    ]
}

fn rust_golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/rust")
        .join(name)
}

fn rust(schema: &Schema) -> String {
    emit_rust(schema, "app_wiring::flat").expect("the typed layer is written")
}

// Scenario: the Rust typed layer of the small schema and of every shape,
// each against its golden file – what a shell reads and sends, type by
// type. A change of the layer regenerates them: `cargo test -p
// amboss_schema --test schema_tests -- --ignored regenerate_rust_goldens`.
#[test]
fn the_rust_layer_is_its_golden() {
    for (name, schema) in rust_goldens() {
        let golden = std::fs::read_to_string(rust_golden_path(name)).unwrap_or_default();
        assert_eq!(
            rust(&schema),
            golden,
            "tests/rust/{name} differs: regenerate it with `cargo test -p amboss_schema --test \
             schema_tests -- --ignored regenerate_rust_goldens`"
        );
    }
}

#[test]
#[ignore = "rewrites tests/rust/*.rs"]
fn regenerate_rust_goldens() {
    for (name, schema) in rust_goldens() {
        let path = rust_golden_path(name);
        std::fs::create_dir_all(path.parent().expect("tests/rust")).expect("tests/rust");
        std::fs::write(path, rust(&schema)).expect("the golden is written");
    }
}

// Scenario: the Rust typed layer of every shape, shape by shape: a table a
// struct of `pub` fields read whole by `from_bytes` – named, tuple or unit
// as the app's –, a union an enum whose member this build does not know
// is an error when read, an enum of its `#[repr]` with `value()` and
// `of(value)`, an optional scalar from its wrapper, a newtype a tuple
// struct, `[u8; N]` an array, a UUID 16 bytes, a set and a map their
// ordered forms, a tuple a tuple, a `Box` kept, the helper tables folded
// into them; a type holding a float derives no `Eq`.
#[test]
fn the_rust_layer_maps_each_shape() {
    let layer = rust(&every_root());
    for line in [
        "use app_wiring::flat as amboss_flat;",
        "fn present<T>(value: Option<T>, at: &str) -> Result<T, amboss_flat::FlatError> {",
        "#[derive(Debug, Clone, PartialEq)]\npub struct Shelf {",
        "    pub title: String,",
        "    pub index: usize,",
        "    pub ratio: f64,",
        "    pub key: RootKey,",
        "    pub maybe_count: Option<u32>,",
        "    pub rows: Vec<Vec<u32>>,",
        "    pub notes: Vec<Option<String>>,",
        "    pub hash: [u8; 32],",
        "    pub borrowed_bytes: Vec<u8>,",
        "    pub id: [u8; 16],",
        "    pub by_key: ::std::collections::BTreeMap<RootKey, u32>,",
        "    pub keys: ::std::collections::BTreeSet<RootKey>,",
        "    pub pair: (RootKey, Book),",
        "    pub boxed: Box<Book>,",
        "    pub fn from_bytes(bytes: &[u8]) -> Result<Self, amboss_flat::FlatError> {",
        "            title: present(__table.string(4)?, \"Shelf.title\")?.to_string(),",
        "            count: __table.scalar::<u32>(8, 0)?,",
        "            index: amboss_flat::narrow::<usize, u64>(__table.scalar::<u64>(14, 0)?, \
         \"Shelf.index\")?,",
        "            key: RootKey(PublicKey(amboss_flat::byte_array::<33>(present(__table.bytes(20)?, \
         \"Shelf.key\")?, \"Shelf.key\")?)),",
        "            kind: Kind::of(__table.scalar::<u8>(24, 0)?)?,",
        "            cover: Cover::read_flat(present(__table.union(26, 28)?, \"Shelf.cover\")?)?,",
        "            maybe_count: __table.table(30)?.map(|__x0| __x0.scalar::<u32>(4, 0)).\
         transpose()?,",
        "            maybe_cover: __table.union(36, 38)?.map(Cover::read_flat).transpose()?,",
        "            books: present(__table.vector(40)?, \"Shelf.books\")?.tables()?.into_iter().\
         map(Book::read_flat).collect::<Result<Vec<_>, amboss_flat::FlatError>>()?,",
        "            counts: present(__table.vector(46)?, \"Shelf.counts\")?.scalars::<u32>()?,",
        "            boxed: Box::new(Book::read_flat(present(__table.table(72)?, \"Shelf.boxed\")?)?),",
        "#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]\npub enum Cover {",
        "    Printed(String),",
        "    Painted { by: String, year: u16 },",
        "            __tag => Err(amboss_flat::FlatError::unknown_variant(\"Cover\", \
         u16::from(__tag))),",
        "#[repr(u8)]\npub enum Kind {",
        "    Novel = 0,",
        "    pub fn of(value: u8) -> Result<Self, amboss_flat::FlatError> {",
        "pub struct Point(pub i32, pub i32);",
        "pub struct Marker;",
        "pub struct PublicKey(pub [u8; 33]);",
        "pub struct RootKey(pub PublicKey);",
        "#[allow(non_camel_case_types, reason = \"the schema's name\")]\npub struct View_Covers {",
        "pub struct ErrorMessage {",
        "    NotPersisted { error: String, url: String },",
        "    OutsideJobRun,",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    for folded in [
        "OptU32",
        "CoverEntry",
        "RootKeyU32Entry",
        "RootKeyBookTuple",
        "Cover_Painted",
        "Cover_Plain",
        "Unit",
    ] {
        assert!(
            !layer.contains(&format!("pub struct {folded}")),
            "`{folded}` is folded, no struct"
        );
    }
}

// Scenario: the Rust layer of marked types: none of them derives `Debug`,
// each has its own, its name and "withheld" – the newtype's too –; what is
// not marked is written as without the marks, byte for byte.
#[test]
fn the_rust_layer_prints_no_withheld_value() {
    let marked = rust(&withheld_schema());
    let unmarked = rust(&unmarked_schema());
    let names = ["Access", "CaseKey", "Combination", "Loan", "Shade"];
    let mut without = marked.clone();
    for name in names {
        let debug = format!(
            "\nimpl ::core::fmt::Debug for {name} {{\n    \
             fn fmt(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {{\n        \
             formatter.write_str(\"{name}(withheld)\")\n    \
             }}\n\
             }}\n"
        );
        assert_eq!(marked.matches(&debug).count(), 1, "{name}'s `Debug`");
        without = without.replace(&debug, "");
    }
    assert_eq!(without.matches("#[derive(Clone, ").count(), names.len());
    assert_eq!(
        without.replace("#[derive(Clone, ", "#[derive(Debug, Clone, "),
        unmarked
    );
}

// Scenario: the schema mapped twice, and with its views in another order.
// The Rust typed layer is the same bytes each time.
#[test]
fn the_same_schema_writes_the_same_rust() {
    assert_eq!(rust(&every_root()), rust(&every_root()));
    let mut roots = calls();
    roots
        .views
        .push(view_root("shelf", parse_quote!(Shelf<'a>)));
    roots.views.push(view_root("marker", parse_quote!(Marker)));
    let mut reversed = roots.clone();
    reversed.views.reverse();
    assert_eq!(
        rust(&schema(EVERY_SHAPE, &roots)),
        rust(&schema(EVERY_SHAPE, &reversed))
    );
}

// Scenario: Rust's keywords as names – the fields `type` and `match`, a
// command's parameter `loop` – are raw identifiers in the layer, `default`
// (no keyword) is kept.
#[test]
fn rust_keywords_are_raw_identifiers() {
    let source = "
        pub struct Setting { pub r#type: u32, pub r#match: Option<String>, pub default: u8 }
    ";
    let mut roots = view("setting", parse_quote!(Setting));
    roots.models.push(ModelRoots {
        model: parse_quote!(SettingModel),
        commands: vec![CallRoot {
            name: parse_quote!(relocate),
            params: vec![(parse_quote!(r#loop), parse_quote!(u8))],
            returns: None,
        }],
        queries: Vec::new(),
    });
    let layer = rust(&schema(source, &roots));
    for line in [
        "    pub r#type: u32,",
        "            r#type: __table.scalar::<u32>(4, 0)?,",
        "    pub r#match: Option<String>,",
        "            r#match: __table.string(6)?.map(|__x0| __x0.to_string()),",
        "    pub default: u8,",
        "    pub fn relocate(r#loop: u8) -> Vec<u8> {",
        "        let __f0 = r#loop;",
        "    Relocate { r#loop: u8 },",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
}

// Scenario: names the Rust layer cannot give – a type hiding a prelude type
// the layer names bare (`Option`), a field starting with `__` (the layer's
// own), two models sending from one module in snake case. Each is
// refused, naming it; a field `String` is Rust's, no type of the app.
#[test]
fn names_rust_cannot_take_are_refused() {
    let source = "
        pub struct Odd {
            pub text: String,
            pub maybe: Option,
            pub __hidden: u8,
            pub held: Held,
        }
        pub struct Option { pub at: u8 }
        pub struct Held(pub Odd2);
        pub struct Odd2 { pub at: u8 }
    ";
    let mut roots = view("odd", parse_quote!(Odd));
    for model in ["HTTPModel", "HttpModel"] {
        roots.models.push(ModelRoots {
            model: syn::Ident::new(model, proc_macro2::Span::call_site()),
            commands: vec![CallRoot {
                name: parse_quote!(clear),
                params: Vec::new(),
                returns: None,
            }],
            queries: Vec::new(),
        });
    }
    assert_eq!(
        refused_names(source, &roots),
        [
            told(
                "__hidden",
                "is taken by the generated Rust code",
                "field `__hidden` of `Odd` (crate::fixture:5:17)",
                &["the Rust typed layer's own names begin with `__`"],
            ),
            told(
                "Option",
                "is taken by the generated Rust code",
                "struct `Option` (crate::fixture:8:20)",
                &["the Rust typed layer names Rust's `Option`, which the type would hide"],
            ),
            told(
                "HttpModel",
                "is taken by the generated Rust and Swift code",
                "model `HttpModel`",
                &[
                    "clashes with model `HTTPModel`: both are named `eventHttpmodel` in flatc's \
                     Swift code",
                    "clashes with model `HTTPModel`: the Rust typed layer sends from a module \
                     `http_model_event` for both",
                ],
            ),
        ]
    );
}

// Scenario: a set's element and a map's key holding a float, by which the
// Rust layer would order them. Each is refused by the layer.
#[test]
fn what_the_rust_layer_cannot_order_is_refused() {
    let source = "
        pub struct Odd { pub ratios: HashSet<Ratio>, pub by_ratio: BTreeMap<Ratio, u8> }
        pub struct Ratio { pub value: f32 }
    ";
    let schema = schema(source, &view("odd", parse_quote!(Odd)));
    let refused = emit_rust(&schema, "app_wiring::flat").expect_err("refused");
    assert_eq!(
        refused.problems,
        [
            "a map keyed by `Ratio` holds a float in its key: the Rust typed layer holds a map \
             in its keys' order",
            "a set of `Ratio` holds a float: the Rust typed layer holds a set in its elements' \
             order",
        ]
    );
}

// Scenario: a type holding itself through a `Box` – a struct through an
// `Option<Box<…>>`, a union through `Box`es – keeps the `Box` and its
// size; one holding itself through a reference, by value once owned, is
// refused.
#[test]
fn what_holds_itself_keeps_its_box_or_is_refused() {
    let source = "
        pub struct Node { pub value: u32, pub next: Option<Box<Node>> }
        pub enum Expr { Number(u32), Negated(Box<Expr>), Sum { left: Box<Expr>, right: Box<Expr> } }
        pub struct Pair { pub node: Node, pub expr: Expr }
    ";
    let layer = rust(&schema(source, &view("pair", parse_quote!(Pair))));
    for line in [
        "    pub next: Option<Box<Node>>,",
        "            next: match __table.table(6)? { Some(__x0) => \
         Some(Box::new(Node::read_flat(__x0)?)), None => None },",
        "    Negated(Box<Expr>),",
        "    Sum { left: Box<Expr>, right: Box<Expr> },",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    let source = "
        pub struct Ring<'a> { pub value: u32, pub next: Option<&'a Ring<'a>> }
    ";
    let refused = emit_rust(
        &schema(source, &view("ring", parse_quote!(Ring<'a>))),
        "app_wiring::flat",
    )
    .expect_err("refused");
    assert_eq!(
        refused.problems,
        [
            "`Ring` holds itself by value (through an `Option`, a reference or a newtype): the \
             Rust typed layer owns its values; hold it in a `Box` or a `Vec`"
        ]
    );
}

// Scenario: the shapes beside every shape's: an array of a number's length
// read as an array, its length checked – of bytes and of scalars –, one of
// a constant's length a `Vec`; an `Option` of a vector, of bytes, of a set
// and of a map, absent for `None`; tuples of one, of two and of thirteen
// items – the last a struct of its table, as Rust derives nothing for so
// long a tuple.
#[test]
fn the_rust_layer_takes_arrays_options_of_vectors_and_tuples_of_any_size() {
    let thirteen: syn::Type = parse_quote!((u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8));
    let roots = Roots {
        models: vec![ModelRoots {
            model: parse_quote!(OddModel),
            commands: vec![CallRoot {
                name: parse_quote!(add),
                params: vec![
                    (parse_quote!(seed), parse_quote!([u8; SEED_BYTES])),
                    (parse_quote!(corners), parse_quote!([u32; 4])),
                    (parse_quote!(tags), parse_quote!(Option<Vec<u32>>)),
                    (parse_quote!(blob), parse_quote!(Option<Vec<u8>>)),
                    (parse_quote!(set), parse_quote!(Option<BTreeSet<u32>>)),
                    (
                        parse_quote!(map),
                        parse_quote!(Option<BTreeMap<u32, String>>),
                    ),
                    (parse_quote!(one), parse_quote!((u8,))),
                    (parse_quote!(two), parse_quote!((u8, u16))),
                    (parse_quote!(thirteen), thirteen),
                ],
                returns: None,
            }],
            queries: Vec::new(),
        }],
        ..Roots::default()
    };
    let layer = rust(&schema("", &roots));
    for line in [
        "    Add { seed: Vec<u8>, corners: [u32; 4], tags: Option<Vec<u32>>, blob: \
         Option<Vec<u8>>, set: Option<::std::collections::BTreeSet<u32>>, map: \
         Option<::std::collections::BTreeMap<u32, String>>, one: (u8,), two: (u8, u16), \
         thirteen: U8U8U8U8U8U8U8U8U8U8U8U8U8Tuple },",
        "                seed: present(__union.table.bytes(4)?, \"OddModelCommand::Add.seed\")?\
         .to_vec(),",
        "                corners: amboss_flat::array_of::<_, 4>(present(__union.table.vector(6)?, \
         \"OddModelCommand::Add.corners\")?.scalars::<u32>()?, \"OddModelCommand::Add.corners[]\")?,",
        "                tags: __union.table.vector(8)?.map(|__x1| __x1.scalars::<u32>()).transpose()?,",
        "                blob: __union.table.bytes(10)?.map(|__x3| __x3.to_vec()),",
        "                set: match __union.table.vector(12)? { Some(__x4) => \
         Some(__x4.scalars::<u32>()?.into_iter().collect::<::std::collections::BTreeSet<_>>()), \
         None => None },",
        "                one: { let __t8 = present(__union.table.table(16)?, \
         \"OddModelCommand::Add.one\")?; (__t8.scalar::<u8>(4, 0)?,) },",
        "pub struct U8U8U8U8U8U8U8U8U8U8U8U8U8Tuple(pub u8, pub u8, pub u8, pub u8, pub u8, pub u8, \
         pub u8, pub u8, pub u8, pub u8, pub u8, pub u8, pub u8);",
        "/// A Rust tuple of more than twelve items, by position.",
        "        let __f1 = __fbb.create_vector(corners.as_slice());",
        "        let __f3 = tags.as_ref().map(|__x2| __fbb.create_vector(__x2.as_slice()));",
        "            let __l10: Vec<_> = __x8.iter().copied().collect();",
        "            let __f41 = thirteen.12;",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
}

// Scenario: what a shell sends, from every shape: a command writes its
// `EventMessage` – its table, then the model's and the message's, each
// union member's tag its index from 1 –, a query its `QueryMessage`, a
// view's arguments its `ViewArgs_<View>`, each from the types the layer
// reads, with `FlatBufferBuilder`. A scalar is written as the core writes
// it (left out at its default), an enum by its value, an `Option` absent
// for `None`, a set and a map in their order, a union at its two slots.
#[test]
fn the_rust_layer_writes_what_a_shell_sends() {
    let layer = rust(&every_root());
    for line in [
        "fn message(\n    mut builder: amboss_flat::flatbuffers::FlatBufferBuilder<'_>,",
        "pub mod shelf_model_event {\n    use super::*;",
        "    pub fn add_book(title: String, cover: Cover) -> Vec<u8> {",
        "        message(__builder, __call, 1, 1)",
        "        message(__builder, __call, 2, 1)",
        "    pub fn shelve(\n        shelf: Shelf,\n        wrapped: Wrapped,\n        serials: \
         ::std::collections::BTreeSet<Serial>,\n        maybe_serial: Option<Serial>,\n        \
         nothing: (),\n    ) -> Vec<u8> {",
        "        let __f1 = wrapped.0.write_flat(__fbb);",
        "            let __l3: Vec<_> = serials.iter().map(|__x2| __x2.0).collect();",
        "        let __f10 = { let () = nothing; amboss_flat::empty_table(__fbb) };",
        "pub mod tally_model_event {",
        "    pub fn count(by: Option<u32>) -> Vec<u8> {",
        "        message(__builder, __call, 1, 2)",
        "pub mod shelf_model_queries {",
        "    pub fn count_of(kind: Kind) -> Vec<u8> {",
        "pub mod view_args {",
        "    pub fn covers(kind: Kind, from: Option<u32>) -> Vec<u8> {",
        "        amboss_flat::finish(__builder, __args)",
        "            Self::Plain => amboss_flat::UnionOffset::new(1, amboss_flat::empty_table(__fbb)),",
        "            Self::Painted { by: __b0, year: __b1 } => amboss_flat::UnionOffset::new(3, {",
        "        let __f8 = __fbb.create_vector(self.key.0.0.as_slice());",
        "        let __f10 = self.kind.value();",
        "        let __f11 = self.cover.write_flat(__fbb);",
        "        let __f15 = self.maybe_count.as_ref().map(|__x12| {",
        "        __fbb.push_slot::<u32>(8, __f2, 0);",
        "        __fbb.push_slot::<u8>(26, __f11.tag, 0);",
        "        __fbb.push_slot_always(28, __f11.value);",
        "        if let Some(__u27) = __f26 {",
        "        let __f39 = __fbb.create_vector(self.counts.as_slice());",
        "            let __l64: Vec<_> = self.by_key.iter().map(|(__k59, __v60)| {",
        "        let __s109 = __fbb.start_table();",
        "    fn write_flat(&self) -> amboss_flat::InlineStruct<20, 4> {",
        "        __s.put::<u16>(16, self.tilt[1]);",
        "            amboss_flat::struct_vector(__fbb, &__l95)",
        "        amboss_flat::push_struct(__fbb, 76, __f93);",
    ] {
        assert!(layer.contains(line), "the layer lacks `{line}`:\n{layer}");
    }
    let card = rust(&card_schema());
    assert!(
        !card.contains("// What a shell sends."),
        "a schema without a call or a view's arguments sends nothing:\n{card}"
    );
}

// Scenario: a Rust shell's build writes the typed layer into its file;
// written again unchanged, the file stays as it is.
#[test]
fn the_schemas_rust_file_is_written() {
    let dir = std::env::temp_dir().join(format!("amboss_schema_rust_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("out/app_layer.rs");
    let files = RustFiles {
        rust: &file,
        flat: "app_wiring::flat",
    };
    let written = write_rust(&card_schema(), &files).expect("written");
    assert_eq!(written, file);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        rust(&card_schema())
    );
    let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
    write_rust(&card_schema(), &files).expect("written again");
    assert_eq!(
        std::fs::metadata(&file).unwrap().modified().unwrap(),
        modified
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// Scenario: a command named as a raw identifier (`r#move`), a field and a
// parameter too (`r#type`), and a view (`r#match`). The schema names each
// without its `r#` (`BoardModelCommand_Move`, `type`, `ViewArgs_Match`),
// and every layer writes them as its language spells them – the Rust one
// raw again (`r#move`, `r#type`), the others as plain names, a keyword
// escaped (`$in`, `` `in` ``).
#[test]
fn a_raw_identifier_names_what_it_names() {
    let source = "pub struct Piece { pub r#type: String, pub r#in: u32 }";
    let roots = Roots {
        views: vec![ViewRoot {
            name: parse_quote!(r#match),
            params: vec![(parse_quote!(r#type), parse_quote!(u32))],
            returns: Some(parse_quote!(Piece)),
        }],
        models: vec![ModelRoots {
            model: parse_quote!(BoardModel),
            commands: vec![CallRoot {
                name: parse_quote!(r#move),
                params: vec![
                    (parse_quote!(r#type), parse_quote!(String)),
                    (parse_quote!(piece), parse_quote!(Piece)),
                ],
                returns: None,
            }],
            queries: Vec::new(),
        }],
        ..Roots::default()
    };
    let schema = schema(source, &roots);
    assert_eq!(
        fields(&schema, "BoardModelCommand_Move"),
        field_list(&[("type", "string", 0), ("piece", "Piece", 1)])
    );
    assert_eq!(
        fields(&schema, "Piece"),
        field_list(&[("type", "string", 0), ("in", "uint", 1)])
    );
    assert_eq!(
        fields(&schema, "ViewArgs_Match"),
        field_list(&[("type", "uint", 0)])
    );
    let fbs = emit_fbs(&schema.types);
    assert!(!fbs.contains("r#"), "{fbs}");
    assert!(fbs.contains("table BoardModelCommand_Move {\n  type: string (required);"));
    let layers = [
        (
            "Dart",
            dart(&schema),
            [
                "static $typed.Uint8List move({required $core.String type, required PieceT piece})",
                "static $typed.Uint8List match({required $core.int type})",
                "late final $core.int $in = _flat.$in;",
            ],
        ),
        (
            "Kotlin",
            kotlin(&schema),
            [
                "fun move(type: kotlin.String, piece: Piece): kotlin.ByteArray",
                "fun match(type: kotlin.UInt): kotlin.ByteArray",
                "val `in`: kotlin.UInt,",
            ],
        ),
        (
            "Swift",
            swift(&schema),
            [
                "public static func move(type: Swift.String, piece: Piece) -> [Swift.UInt8]",
                "public static func match(type: Swift.UInt32) -> [Swift.UInt8]",
                "public let `in`: Swift.UInt32",
            ],
        ),
        (
            "Rust",
            rust(&schema),
            [
                "pub fn r#move(r#type: String, piece: Piece) -> Vec<u8>",
                "pub fn r#match(r#type: u32) -> Vec<u8>",
                "pub r#in: u32,",
            ],
        ),
    ];
    for (language, layer, written) in layers {
        for line in written {
            assert!(
                layer.contains(line),
                "the {language} layer writes `{line}`:\n{layer}"
            );
        }
    }
}
