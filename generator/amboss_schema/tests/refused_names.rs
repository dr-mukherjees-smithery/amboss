//! The names with which something a shell compiles does not compile, each
//! refused when the schema is built, naming its type and what to rename.
//! That the list is the right one is `amboss_flat_tests`' `tests/names.rs`,
//! which compiles them.

use amboss_schema::{
    CallRoot, CrossingType, Field, FlatType, Mapped, ModelRoots, Origin, PHRASE_UNION, Roots,
    Schema, SchemaError, Shape, ShellFnRoot, Text, TypeRegistry, UnionMember, ViewRoot, emit_dart,
    emit_fbs, emit_kotlin, emit_rust, emit_swift, reachable,
};
use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
use pretty_assertions::assert_eq;
use syn::parse_quote;

/// The types the fixtures hold a value of.
const HELD: &str = "
    pub struct Book { pub title: String }
    pub struct Dot { pub x: f32, pub y: f32 }
    pub enum Kind { Novel, Poem }
    pub enum Cover { Plain, Printed(String) }
";

/// The schema of `source`, beside [`HELD`], reached from the roots.
fn mapped(source: &str, roots: &Roots) -> Result<Schema, SchemaError> {
    let file = ParsedFile {
        base_path: parse_quote!(crate::fixture),
        source_code: SourceCodeString(format!("{HELD}{source}")),
    };
    let registry = TypeRegistry::build([&file]).expect("the fixture parses");
    reachable(&registry, &[], roots)
}

/// A view of `Shown`, all a shell reads.
fn shown() -> Roots {
    Roots {
        views: vec![ViewRoot {
            name: parse_quote!(shown),
            params: Vec::new(),
            returns: Some(parse_quote!(Shown)),
        }],
        ..Roots::default()
    }
}

/// A command of `Shelf`, sending a `Shown`, with parameters of its own.
fn sent(params: Vec<(syn::Ident, syn::Type)>) -> Roots {
    Roots {
        models: vec![ModelRoots {
            model: parse_quote!(Shelf),
            commands: vec![CallRoot {
                name: parse_quote!(send),
                params,
                returns: None,
            }],
            queries: Vec::new(),
        }],
        ..Roots::default()
    }
}

/// Why the schema of `source` is refused.
fn refused(source: &str, roots: &Roots) -> Vec<String> {
    let refused = mapped(source, roots).expect_err("the fixture is refused");
    assert_eq!(refused.problems, Vec::<String>::new());
    refused.names
}

/// Why a type named in lower case is refused, and one beginning with `_`.
const LOWER_CASE: &str = "its first letter is lower case, as in the fields, parameters and locals \
                          of the generated code, and it may collide with one";
const KOTLINS: &str = "the Kotlin typed layer's own names begin with `_`";
const SWIFTS: &str = "the Swift typed layer's own names begin with `_`";

/// What the app is told of a refused name: in which languages and where, and
/// why, a line each.
fn told(name: &str, said: &str, what: &str, why: &[&str]) -> String {
    format!(
        "the name `{name}` {said} and has to change: {what}\n  {}",
        why.join("\n  ")
    )
}

/// `source` is no schema's refusal, and every layer is written of it.
fn taken(source: &str, roots: &Roots) -> Schema {
    let schema = mapped(source, roots).unwrap_or_else(|error| panic!("{error}"));
    emit_dart(&schema, "files_amboss_generated.dart").expect("the Dart layer");
    emit_swift(&schema, "files_generated.swift").expect("the Swift layer");
    emit_kotlin(&schema, "fixture").expect("the Kotlin layer");
    emit_rust(&schema, "amboss_core::flat").expect("the Rust layer");
    schema
}

// Scenario: a table and a struct hold a field of each name flatc's Dart or
// Swift code has for itself, or that is a keyword flatc's Swift does not
// escape. Each is refused, naming the type and the field.
#[test]
fn a_field_named_as_what_flatcs_code_has_is_refused_naming_type_and_field() {
    let refused = refused(
        "
        pub struct Shown {
            pub reader: String, pub r#override: u32, pub int: Kind, pub r#as: String,
            pub r#await: u32, pub precedencegroup: Cover, pub fbb: Vec<Book>,
            pub fb_builder: bool, pub dot: Inline,
        }
        pub struct Inline { pub reader: u8, pub fb_builder: Dot, pub read: u16, pub modify: bool }
        ",
        &shown(),
    );
    assert_eq!(
        refused,
        [
            told(
                "reader",
                "is taken by the generated Dart code",
                "field `reader` of `Shown` (crate::fixture:8:17)",
                &["flatc's Dart reader has a `reader` of its own"],
            ),
            told(
                "override",
                "is taken by the generated Dart code",
                "field `override` of `Shown` (crate::fixture:8:37)",
                &["flatc's Dart reader names `override`, which the getter would hide"],
            ),
            told(
                "int",
                "is taken by the generated Dart code",
                "field `int` of `Shown` (crate::fixture:8:58)",
                &["flatc's Dart reader names the type `int`, which the getter would hide"],
            ),
            told(
                "as",
                "is reserved in Swift",
                "field `as` of `Shown` (crate::fixture:8:73)",
                &["flatc's Swift code writes Swift's keyword `as` as it is"],
            ),
            told(
                "await",
                "is reserved in Swift",
                "field `await` of `Shown` (crate::fixture:9:17)",
                &["flatc's Swift code writes Swift's keyword `await` as it is"],
            ),
            told(
                "precedencegroup",
                "is reserved in Swift",
                "field `precedencegroup` of `Shown` (crate::fixture:9:35)",
                &["flatc's Swift code writes Swift's keyword `precedencegroup` as it is"],
            ),
            told(
                "fbb",
                "is taken by the generated Swift code",
                "field `fbb` of `Shown` (crate::fixture:9:63)",
                &["flatc's Swift code names the builder it writes into `fbb`"],
            ),
            told(
                "fb_builder",
                "is taken by the generated Dart code",
                "field `fb_builder` of `Shown` (crate::fixture:10:17)",
                &["flatc's Dart builder names its `fbBuilder`, which the parameter would hide"],
            ),
            told(
                "reader",
                "is taken by the generated Dart code",
                "field `reader` of `Inline` (crate::fixture:12:33)",
                &["flatc's Dart reader has a `reader` of its own"],
            ),
            told(
                "fb_builder",
                "is taken by the generated Dart code",
                "field `fb_builder` of `Inline` (crate::fixture:12:49)",
                &["flatc's Dart builder names its `fbBuilder`, which the parameter would hide"],
            ),
            told(
                "read",
                "is reserved in Swift",
                "field `read` of `Inline` (crate::fixture:12:70)",
                &[
                    "flatc's Swift struct hands it out as `{ _read }`, which Swift takes for an \
                     accessor of that kind",
                ],
            ),
            told(
                "modify",
                "is reserved in Swift",
                "field `modify` of `Inline` (crate::fixture:12:85)",
                &[
                    "flatc's Swift struct hands it out as `{ _modify }`, which Swift takes for an \
                     accessor of that kind",
                ],
            ),
        ]
    );
}

// Scenario: the same names where flatc's code compiles with them – a union
// the `.fbs` renames (`override`, `as`, `await`), a table's string
// `fb_builder` and its scalar `unsafe`, a struct's `unsafe`, `fbb` and enum
// `read`, a struct's array `reader` (`reader_0`, …) – and neighbours of
// them. None is refused.
#[test]
fn a_name_flatcs_code_takes_there_is_not_refused() {
    taken(
        "
        pub struct Shown {
            pub r#override: Cover, pub r#as: Cover, pub r#await: Cover,
            pub fb_builder: String, pub r#unsafe: u32, pub read: u32, pub modify: Dot,
            pub readers: u32, pub int_: u32, pub fb: u32, pub dot: Inline,
        }
        pub struct Inline {
            pub r#unsafe: Dot, pub fbb: u8, pub read: Kind, pub reader: [u8; 2], pub r#in: u8,
        }
        ",
        &shown(),
    );
}

// Scenario: a field `bool` beside a flag, a field `double` beside floats,
// a struct inline as a table's field `unsafe`. Refused; `bool` in a table
// without a flag and `double` in one without a float are not.
#[test]
fn a_field_named_as_a_type_flatcs_class_names_is_refused_where_it_does() {
    assert_eq!(
        refused(
            "
            pub struct Shown {
                pub bool: String, pub flags: Vec<bool>, pub double: f64, pub r#unsafe: Dot,
                pub inline: Inline,
            }
            pub struct Inline { pub double: u8, pub ratios: [f32; 2] }
            ",
            &shown(),
        ),
        [
            told(
                "bool",
                "is taken by the generated Dart code",
                "field `bool` of `Shown` (crate::fixture:8:21)",
                &["flatc's Dart reader names the type `bool`, which the getter would hide"],
            ),
            told(
                "double",
                "is taken by the generated Dart code",
                "field `double` of `Shown` (crate::fixture:8:61)",
                &["flatc's Dart reader names the type `double`, which the getter would hide"],
            ),
            told(
                "unsafe",
                "is reserved in Swift",
                "field `unsafe` of `Shown` (crate::fixture:8:78)",
                &["flatc's Swift code writes Swift's keyword `unsafe` as it is"],
            ),
            told(
                "double",
                "is taken by the generated Dart code",
                "field `double` of `Inline` (crate::fixture:11:37)",
                &["flatc's Dart reader names the type `double`, which the getter would hide"],
            ),
        ]
    );
    taken(
        "
        pub struct Shown { pub bool: String, pub double: Bool2, pub maybe: Option<bool> }
        pub struct Bool2 { pub bool: String, pub double: i64 }
        ",
        &shown(),
    );
}

// Scenario: a union's field whose name ends in an underscore, which flatc
// converts in two ways: it names the union's type `cover_type` and reads
// `cover_Type`. Refused; a string's and a union's ending in two are not
// (`cover__` is `cover_` both ways).
#[test]
fn a_union_flatc_names_two_ways_is_refused() {
    assert_eq!(
        refused(
            "pub struct Shown { pub cover_: Cover, pub last_: Option<Cover> }",
            &shown(),
        ),
        [("cover_", 24), ("last_", 43)].map(|(name, column)| told(
            name,
            "is no name in the generated Dart and Swift code",
            &format!("field `{name}` of `Shown` (crate::fixture:6:{column})"),
            &[&format!(
                "flatc's Dart and Swift code reads the union's type as `{name}Type`, and names \
                 it `{name}type`"
            )],
        ))
    );
    taken(
        "pub struct Shown { pub title_: String, pub cover__: Cover }",
        &shown(),
    );
}

// Scenario: a union's field `runtime`, whose type flatc's Dart reader names
// `runtimeType`, a member of every object. Refused; a string's, and unions
// whose types are no member's (`hash`, `to`), are not.
#[test]
fn a_union_whose_type_is_named_as_a_member_of_darts_object_is_refused() {
    assert_eq!(
        refused("pub struct Shown { pub runtime: Option<Cover> }", &shown()),
        [told(
            "runtime",
            "is reserved in Dart",
            "field `runtime` of `Shown` (crate::fixture:6:24)",
            &[
                "flatc's Dart reader names the union's type `runtimeType`, as a member of \
                     every Dart object",
            ],
        )]
    );
    taken(
        "pub struct Shown { pub kept: Kept, pub hash: Cover, pub to: Cover }
         pub struct Kept { pub runtime: String }",
        &shown(),
    );
}

// Scenario: fields named as a property of flatc's Swift reader beside them
// – a list's `…_count` and `has_…`, a text's `…_segment_array`, an inline
// struct's `mutable_…`. Refused, naming both, where they are a property too;
// a field that is a function alone – a data enum, a list of anything but
// numbers – is not, nor one named as a list's function
// (`with_unsafe_pointer_to_…`, a list of structs' `mutable_…`).
#[test]
fn a_field_is_refused_beside_a_property_of_flatcs_swift_reader() {
    let refused = refused(
        "
        pub struct Shown {
            pub bytes: Vec<u8>, pub bytes_count: u32, pub has_bytes: Vec<u32>,
            pub books: Vec<Book>, pub books_count: Cover, pub has_books: Vec<Book>,
            pub title: String, pub title_segment_array: Dot,
            pub name: String, pub name_segment_array: Vec<String>,
            pub dot: Dot, pub mutable_dot: Kind,
            pub dots: Vec<Dot>, pub mutable_dots: u32, pub with_unsafe_pointer_to_dots: u32,
        }
        ",
        &shown(),
    );
    let beside = |name: &str, at: &str, first: &str, accessor: &str| {
        told(
            name,
            "is taken by the generated Swift code",
            &format!("field `{name}` of `Shown` (crate::fixture:{at})"),
            &[&format!(
                "clashes with field {first}: flatc's Swift reader names an accessor of both \
                 `{accessor}`"
            )],
        )
    };
    let bytes = "`bytes` of `Shown` (crate::fixture:8:17)";
    let title = "`title` of `Shown` (crate::fixture:10:17)";
    let dot = "`dot` of `Shown` (crate::fixture:12:17)";
    assert_eq!(
        refused,
        [
            beside("bytes_count", "8:37", bytes, "bytesCount"),
            beside("has_bytes", "8:59", bytes, "hasBytes"),
            beside("title_segment_array", "10:36", title, "titleSegmentArray"),
            beside("mutable_dot", "12:31", dot, "mutableDot"),
        ]
    );
}

// Scenario: fields named as what flatc derives of a field beside them – a
// vector's `_length`, a string's `_byte_vector`, a union's `Type`, which
// flatc refuses itself; a scalar or a struct named as a method flatc's Dart
// builder names of a field held by its offset. Refused, naming both; a
// scalar beside a scalar, and what is held by its offset too, are not.
#[test]
fn fields_flatc_names_alike_are_refused_naming_both() {
    let refused = refused(
        "
        #[allow(non_snake_case)]
        pub struct Shown {
            pub bytes: Vec<u8>, pub bytes_length: u32,
            pub books: Vec<Book>, pub booksLength: String,
            pub title: String, pub title_byte_vector: u32,
            pub cover: Cover, pub coverType: u8,
            pub name: String, pub name_offset: u32,
            pub side: Cover, pub side_offset: Dot,
        }
        ",
        &shown(),
    );
    assert_eq!(
        refused,
        [
            told(
                "bytes_length",
                "is taken by the generated Dart and Swift code",
                "field `bytes_length` of `Shown` (crate::fixture:9:37)",
                &[
                    "clashes with field `bytes` of `Shown` (crate::fixture:9:17): flatc takes the \
                     name for what it generates of `bytes`",
                ],
            ),
            told(
                "booksLength",
                "is taken by the generated Dart and Swift code",
                "field `booksLength` of `Shown` (crate::fixture:10:39)",
                &[
                    "clashes with field `books` of `Shown` (crate::fixture:10:17): flatc takes \
                     the name for what it generates of `books`",
                ],
            ),
            told(
                "title_byte_vector",
                "is taken by the generated Dart and Swift code",
                "field `title_byte_vector` of `Shown` (crate::fixture:11:36)",
                &[
                    "clashes with field `title` of `Shown` (crate::fixture:11:17): flatc takes \
                     the name for what it generates of `title`",
                ],
            ),
            told(
                "coverType",
                "is taken by the generated Dart and Swift code",
                "field `coverType` of `Shown` (crate::fixture:12:35)",
                &[
                    "clashes with field `cover` of `Shown` (crate::fixture:12:17): flatc takes \
                     the name for what it generates of `cover`",
                    "clashes with field `cover` of `Shown` (crate::fixture:12:17): flatc's Swift \
                     reader names an accessor of both `coverType`",
                ],
            ),
            told(
                "name_offset",
                "is taken by the generated Dart code",
                "field `name_offset` of `Shown` (crate::fixture:13:35)",
                &[
                    "clashes with field `name` of `Shown` (crate::fixture:13:17): flatc's Dart \
                     builder names a method of each `addNameOffset`",
                ],
            ),
            told(
                "side_offset",
                "is taken by the generated Dart code",
                "field `side_offset` of `Shown` (crate::fixture:14:34)",
                &[
                    "clashes with field `side` of `Shown` (crate::fixture:14:17): flatc's Dart \
                     builder names a method of each `addSideOffset`",
                ],
            ),
        ]
    );
    taken(
        "
        pub struct Shown {
            pub count: u32, pub count_offset: u32, pub count_length: u32,
            pub name: String, pub name_offset: String, pub name_length: u32,
        }
        ",
        &shown(),
    );
}

// Scenario: enums of a variant named as the enum, as what flatc's Dart enum
// names (`StateError`), as what its Swift enum has (`min`, `max`) or as a
// keyword its Swift does not escape. Refused, naming the enum and the
// variant; a data enum's variants so named, and `Await`, are not.
#[test]
fn a_variant_flatcs_code_does_not_take_is_refused_naming_enum_and_variant() {
    let refused = refused(
        "
        pub struct Shown { pub state: Shown_State }
        #[allow(non_camel_case_types)]
        pub enum Shown_State { ShownState, StateError, Min, Max, As, Precedencegroup }
        ",
        &shown(),
    );
    assert_eq!(
        refused,
        [
            told(
                "ShownState",
                "is taken by the generated Dart code",
                "variant `ShownState` of `Shown_State` (crate::fixture:9:32)",
                &["a Dart enum has no value of its own name, `ShownState`"],
            ),
            told(
                "StateError",
                "is taken by the generated Dart code",
                "variant `StateError` of `Shown_State` (crate::fixture:9:44)",
                &["flatc's Dart enum names Dart's `StateError`, which the value would hide"],
            ),
            told(
                "Min",
                "is taken by the generated Swift code",
                "variant `Min` of `Shown_State` (crate::fixture:9:56)",
                &["flatc's Swift enum has a `min` of its own"],
            ),
            told(
                "Max",
                "is taken by the generated Swift code",
                "variant `Max` of `Shown_State` (crate::fixture:9:61)",
                &["flatc's Swift enum has a `max` of its own"],
            ),
            told(
                "As",
                "is reserved in Swift",
                "variant `As` of `Shown_State` (crate::fixture:9:66)",
                &["flatc's Swift code writes Swift's keyword `as` as it is"],
            ),
            told(
                "Precedencegroup",
                "is reserved in Swift",
                "variant `Precedencegroup` of `Shown_State` (crate::fixture:9:70)",
                &["flatc's Swift code writes Swift's keyword `precedencegroup` as it is"],
            ),
        ]
    );
    taken(
        "
        pub struct Shown { pub state: State, pub other: Other }
        pub enum State { Await, Minimum, Plain }
        pub enum Other { Other(u32), Min(u32), Max, As, Await }
        ",
        &shown(),
    );
}

// Scenario: variants spelled in lower case, as Rust takes them with a lint's
// consent – of a fieldless enum: members of a Dart enum and of flatc's, what
// flatc's Swift enum has, Kotlin's modifiers and the members of its enums,
// what the Rust layer names; of any enum: Rust's keywords, spelled raw; of a
// data enum, what the Rust layer's type has. Refused; others of the spelling
// are not.
#[test]
fn a_variant_in_lower_case_is_refused_where_the_generated_code_has_its_name() {
    let refused = refused(
        "
        pub struct Shown { pub state: State, pub other: Other }
        pub enum State { maxValue, hashCode, int, byteSize, data, ordinal, val, r#type, kept }
        pub enum Other { r#type(u32), r#match { by: u32 }, read_flat(u32), val, data(u32), int }
        ",
        &shown(),
    );
    assert_eq!(
        refused,
        [
            told(
                "maxValue",
                "is taken by the generated Dart code",
                "variant `maxValue` of `State` (crate::fixture:8:26)",
                &["flatc's Dart enum has a `maxValue` of its own"],
            ),
            told(
                "hashCode",
                "is reserved in Dart",
                "variant `hashCode` of `State` (crate::fixture:8:36)",
                &["every Dart object has a member `hashCode`"],
            ),
            told(
                "int",
                "is taken by the generated Dart code",
                "variant `int` of `State` (crate::fixture:8:46)",
                &["flatc's Dart enum names Dart's `int`, which the value would hide"],
            ),
            told(
                "byteSize",
                "is taken by the generated Swift code",
                "variant `byteSize` of `State` (crate::fixture:8:51)",
                &["flatc's Swift enum has a `byteSize` of its own"],
            ),
            told(
                "data",
                "is reserved in Kotlin",
                "variant `data` of `State` (crate::fixture:8:61)",
                &["a Kotlin enum has no entry of the name"],
            ),
            told(
                "ordinal",
                "is reserved in Kotlin",
                "variant `ordinal` of `State` (crate::fixture:8:67)",
                &["a Kotlin enum has no entry of the name"],
            ),
            told(
                "val",
                "is reserved in Kotlin, is taken by the generated Rust code",
                "variant `val` of `State` (crate::fixture:8:76)",
                &[
                    "a Kotlin enum has no entry of the name",
                    "the Rust typed layer names a `val` beside it",
                ],
            ),
            told(
                "type",
                "is reserved in Rust",
                "variant `type` of `State` (crate::fixture:8:81)",
                &["the Rust typed layer writes Rust's keyword `type` as it is"],
            ),
            told(
                "type",
                "is reserved in Rust",
                "variant `type` of `Other` (crate::fixture:9:26)",
                &["the Rust typed layer writes Rust's keyword `type` as it is"],
            ),
            told(
                "match",
                "is reserved in Rust",
                "variant `match` of `Other` (crate::fixture:9:39)",
                &["the Rust typed layer writes Rust's keyword `match` as it is"],
            ),
            told(
                "read_flat",
                "is taken by the generated Rust code",
                "variant `read_flat` of `Other` (crate::fixture:9:60)",
                &["the Rust typed layer's enum has a `read_flat` of its own"],
            ),
            told(
                "val",
                "is taken by the generated Rust code",
                "variant `val` of `Other` (crate::fixture:9:76)",
                &["the Rust typed layer names a `val` beside it"],
            ),
        ]
    );
    taken(
        "
        pub struct Shown { pub state: State, pub other: Other }
        pub enum State { kept, size, default, read_flat, title }
        pub enum Other { Held(u32), read_flat { by: u32 }, val(u32), maxValue, of, ordinal }
        ",
        &shown(),
    );
}

// Scenario: a struct named as a Dart type flatc's readers name, a data
// enum's variant whose table flatc names so (`State::Error` is
// `StateError`), and types named as what the Kotlin layer names. Refused,
// naming the type; a data enum named as a Dart type is not, as flatc's Dart
// names no class of it.
#[test]
fn a_type_hiding_what_the_generated_code_names_is_refused() {
    assert_eq!(
        refused(
            "
            pub struct Shown {
                pub list: List, pub state: State, pub bytes: Uint8List,
                pub companion: Companion, pub suppress: Suppress,
            }
            pub struct List { pub title: String }
            pub struct Uint8List { pub first: u8 }
            pub enum State { Fine, Error(String) }
            pub enum Companion { First, Second }
            pub struct Suppress { pub title: String }
            ",
            &shown(),
        ),
        [
            told(
                "List",
                "is taken by the generated Dart code",
                "struct `List` (crate::fixture:11:24)",
                &["flatc's Dart readers name Dart's `List`, which the type would hide"],
            ),
            told(
                "Uint8List",
                "is taken by the generated Dart code",
                "struct `Uint8List` (crate::fixture:12:24)",
                &["flatc's Dart readers name Dart's `Uint8List`, which the type would hide"],
            ),
            told(
                "Error",
                "is taken by the generated Dart code",
                "variant `Error` of `State` (crate::fixture:13:36)",
                &["flatc's Dart readers name Dart's `StateError`, which the type would hide"],
            ),
            told(
                "Companion",
                "is taken by the generated Kotlin code",
                "enum `Companion` (crate::fixture:14:22)",
                &["the Kotlin typed layer names Kotlin's `Companion`, which the type would hide"],
            ),
            told(
                "Suppress",
                "is taken by the generated Kotlin code",
                "struct `Suppress` (crate::fixture:15:24)",
                &["the Kotlin typed layer names Kotlin's `Suppress`, which the type would hide"],
            ),
        ]
    );
    taken(
        "
        pub struct Shown { pub list: StateError, pub errors: States }
        pub enum StateError { First(String), Second }
        pub enum States { Error(String), Fine }
        ",
        &shown(),
    );
}

// Scenario: a struct, a struct inline and a data enum with a name Dart
// takes for a private one. Refused: flatc's class of it, or of its variant's
// table, is none the Dart layer may call.
#[test]
fn a_type_private_in_dart_is_refused() {
    assert_eq!(
        refused(
            "
            pub struct Shown { pub note: _Note, pub spot: _Spot, pub state: _State }
            pub struct _Note { pub title: String }
            pub struct _Spot { pub row: u8 }
            pub enum _State { Open(String) }
            ",
            &shown(),
        ),
        [
            told(
                "_Note",
                "is taken by the generated Kotlin and Swift code, is no name in the generated \
                 Dart code",
                "struct `_Note` (crate::fixture:8:24)",
                &[
                    "flatc's Dart class `_Note` is private to its library",
                    KOTLINS,
                    SWIFTS,
                ],
            ),
            told(
                "_Spot",
                "is taken by the generated Kotlin and Swift code, is no name in the generated \
                 Dart code",
                "struct `_Spot` (crate::fixture:9:24)",
                &[
                    "flatc's Dart class `_Spot` is private to its library",
                    KOTLINS,
                    SWIFTS,
                ],
            ),
            told(
                "_State",
                "is taken by the generated Kotlin and Swift code, is no name in the generated \
                 Dart code",
                "enum `_State` (crate::fixture:10:22)",
                &[
                    "flatc's Dart class `_StateOpen` is private to its library",
                    KOTLINS,
                    SWIFTS,
                ],
            ),
        ]
    );
}

// Scenario: fieldless enums named as flatc's Dart readers, private to their
// library as the enums are – of a table, of an enum and of a data enum's
// type. Refused for Dart too; one named as the reader of no type, and a
// newtype, which is the Dart layer's, are not for Dart.
#[test]
fn an_enum_named_as_one_of_flatcs_dart_readers_is_refused() {
    assert_eq!(
        refused(
            "
            pub struct Shown {
                pub a: _ShownReader, pub b: _KindReader, pub c: _CoverTypeIdReader,
                pub kind: Kind, pub cover: Cover,
            }
            pub enum _ShownReader { First, Second }
            pub enum _KindReader { First, Second }
            pub enum _CoverTypeIdReader { First, Second }
            ",
            &shown(),
        ),
        [
            told(
                "_ShownReader",
                "is taken by the generated Dart, Kotlin and Swift code",
                "enum `_ShownReader` (crate::fixture:11:22)",
                &[
                    "flatc's Dart reader of `Shown` is named so",
                    KOTLINS,
                    SWIFTS,
                ],
            ),
            told(
                "_KindReader",
                "is taken by the generated Dart, Kotlin and Swift code",
                "enum `_KindReader` (crate::fixture:12:22)",
                &["flatc's Dart reader of `Kind` is named so", KOTLINS, SWIFTS,],
            ),
            told(
                "_CoverTypeIdReader",
                "is taken by the generated Dart, Kotlin and Swift code",
                "enum `_CoverTypeIdReader` (crate::fixture:13:22)",
                &[
                    "flatc's Dart reader of `Cover` is named so",
                    KOTLINS,
                    SWIFTS,
                ],
            ),
        ]
    );
    let others = refused(
        "
        pub struct Shown { pub a: _CoverReader, pub b: _KindReader, pub kind: Kind, pub cover: Cover }
        pub enum _CoverReader { First, Second }
        pub struct _KindReader(pub String);
        ",
        &shown(),
    );
    assert_eq!(others.len(), 2);
    assert!(
        others.iter().all(|message| !message.contains("Dart")),
        "{others:?}"
    );
}

// Scenario: a struct and a newtype named `Fn`, of which the Rust layer's
// shell functions are. Refused where the app has a shell function; without
// one the layer names no `Fn`.
#[test]
fn a_type_named_fn_is_refused_beside_a_shell_function() {
    let source = "pub struct Shown { pub held: Fn } pub struct Fn { pub title: String }";
    let newtype = "pub struct Shown { pub held: Fn } pub struct Fn(pub String);";
    let mut roots = shown();
    taken(source, &roots);
    taken(newtype, &roots);
    roots.shell_fns.push(ShellFnRoot {
        name: parse_quote!(doubled),
        params: Some(vec![(parse_quote!(count), parse_quote!(u32))]),
        returns: Some(parse_quote!(u32)),
    });
    let hidden = |what: &str| {
        told(
            "Fn",
            "is taken by the generated Rust code",
            what,
            &["the Rust typed layer names Rust's `Fn`, which the type would hide"],
        )
    };
    assert_eq!(
        refused(source, &roots),
        [hidden("struct `Fn` (crate::fixture:6:46)")]
    );
    assert_eq!(
        refused(newtype, &roots),
        [hidden("newtype `Fn` (crate::fixture:6:46)")]
    );
}

// Scenario: newtypes – no type of the schema, but one of the layers –
// named as the union and the table of the schema's own a command crosses
// in, and as what the Kotlin layer names. Refused; one named so where no
// command is, and one named as a table of the schema's own that the layers
// fold into the value (`OptU32`, an `Option`'s wrapper), are not.
#[test]
fn a_newtype_named_as_what_the_layers_declare_is_refused() {
    assert_eq!(
        refused(
            "
            pub struct Shown { pub event: Event, pub more: Vec<EventMessage>, pub with: Companion }
            pub struct Event(pub String);
            pub struct EventMessage(pub u32);
            pub struct Companion(pub String);
            ",
            &sent(vec![(parse_quote!(shown), parse_quote!(Shown))]),
        ),
        [
            told(
                "Event",
                "is taken by the generated Dart, Kotlin, Rust and Swift code",
                "newtype `Event` (crate::fixture:8:24)",
                &["the typed layers declare the schema's own `Event`"],
            ),
            told(
                "EventMessage",
                "is taken by the generated Dart, Kotlin, Rust and Swift code",
                "newtype `EventMessage` (crate::fixture:9:24)",
                &["the typed layers declare the schema's own `EventMessage`"],
            ),
            told(
                "Companion",
                "is taken by the generated Kotlin code",
                "newtype `Companion` (crate::fixture:10:24)",
                &["the Kotlin typed layer names Kotlin's `Companion`, which the type would hide"],
            ),
        ]
    );
    taken(
        "pub struct Shown { pub event: Event } pub struct Event(pub String);",
        &shown(),
    );
    let folded = mapped(
        "
        pub struct Shown { pub maybe: Option<u32>, pub named: OptU32 }
        pub struct OptU32(pub String);
        ",
        &shown(),
    );
    assert_eq!(folded.map(|schema| schema.types.len()), Ok(2));
}

// Scenario: a struct, a struct inline, a fieldless enum, a data enum and a
// newtype whose names begin with a lower-case letter – after an underscore,
// and spelled raw, too –, and a model so named with a command and a query.
// Each is refused, once, naming it: Rust warns of such a name, and the
// generated code's fields, parameters and locals are named so. Where flatc's
// Dart takes the name for a type of its own besides, both are told.
#[test]
fn a_type_in_lower_case_is_refused() {
    let mut roots = sent(vec![(parse_quote!(shown), parse_quote!(Shown))]);
    roots.models[0].model = parse_quote!(shelf);
    roots.models[0].queries.push(CallRoot {
        name: parse_quote!(ask),
        params: Vec::new(),
        returns: Some(parse_quote!(u32)),
    });
    assert_eq!(
        refused(
            "
            pub struct Shown {
                pub loan: loan, pub spot: spot, pub state: state, pub cover: cover_kind,
                pub kind: Vec<_kind>, pub of: r#type, pub all: list, pub id: book_id,
                pub other: Option<_id>, pub within: HashMap<u32, r#in>,
            }
            pub struct loan { pub title: String }
            pub struct spot { pub row: u8 }
            #[derive(PartialEq, Eq)]
            pub enum state { First, Second }
            pub enum cover_kind { Plain, Printed(String) }
            #[derive(PartialEq, Eq)]
            pub enum _kind { First, Second }
            pub struct r#type { pub title: String }
            pub struct list { pub title: String }
            pub struct book_id(pub String);
            pub struct _id(pub String);
            pub struct r#in(pub String);
            pub struct shelf { pub loan: loan }
            ",
            &roots,
        ),
        [
            told(
                "loan",
                "may be taken by the generated Dart, Kotlin, Rust and Swift code",
                "struct `loan` (crate::fixture:12:24)",
                &[LOWER_CASE,],
            ),
            told(
                "spot",
                "may be taken by the generated Dart, Kotlin, Rust and Swift code",
                "struct `spot` (crate::fixture:13:24)",
                &[LOWER_CASE,],
            ),
            told(
                "state",
                "may be taken by the generated Dart, Kotlin, Rust and Swift code",
                "enum `state` (crate::fixture:15:22)",
                &[LOWER_CASE,],
            ),
            told(
                "cover_kind",
                "may be taken by the generated Dart, Kotlin, Rust and Swift code",
                "enum `cover_kind` (crate::fixture:16:22)",
                &[LOWER_CASE,],
            ),
            told(
                "_kind",
                "is taken by the generated Kotlin and Swift code, may be taken by the generated \
                 Dart and Rust code",
                "enum `_kind` (crate::fixture:18:22)",
                &[LOWER_CASE, KOTLINS, SWIFTS,],
            ),
            told(
                "type",
                "may be taken by the generated Dart, Kotlin, Rust and Swift code",
                "struct `type` (crate::fixture:19:24)",
                &[LOWER_CASE,],
            ),
            told(
                "list",
                "is taken by the generated Dart code, may be taken by the generated Kotlin, Rust \
                 and Swift code",
                "struct `list` (crate::fixture:20:24)",
                &[
                    "flatc's Dart readers name Dart's `List`, which the type would hide",
                    LOWER_CASE,
                ],
            ),
            told(
                "book_id",
                "may be taken by the generated Dart, Kotlin, Rust and Swift code",
                "newtype `book_id` (crate::fixture:21:24)",
                &[LOWER_CASE,],
            ),
            told(
                "_id",
                "is taken by the generated Kotlin and Swift code, may be taken by the generated \
                 Dart and Rust code",
                "newtype `_id` (crate::fixture:22:24)",
                &[LOWER_CASE, KOTLINS, SWIFTS,],
            ),
            told(
                "in",
                "may be taken by the generated Dart, Kotlin, Rust and Swift code",
                "newtype `in` (crate::fixture:23:24)",
                &[LOWER_CASE,],
            ),
            told(
                "shelf",
                "may be taken by the generated Dart, Kotlin, Rust and Swift code",
                "model `shelf` (crate::fixture:24:24)",
                &[LOWER_CASE,],
            ),
        ]
    );
}

// Scenario: what is no type begins with a lower-case letter – a variant, a
// field, a parameter, a command, a query, a view, a shell function. None is
// refused.
#[test]
fn only_a_type_is_refused_in_lower_case() {
    let mut roots = sent(vec![(parse_quote!(shown), parse_quote!(Shown))]);
    roots.models[0].queries.push(CallRoot {
        name: parse_quote!(ask),
        params: vec![(parse_quote!(at), parse_quote!(u32))],
        returns: Some(parse_quote!(u32)),
    });
    roots.views = shown().views;
    roots.shell_fns.push(ShellFnRoot {
        name: parse_quote!(doubled),
        params: Some(vec![(parse_quote!(count), parse_quote!(u32))]),
        returns: Some(parse_quote!(u32)),
    });
    let schema = mapped(
        "
        pub struct Shown { pub state: State, pub other: Other, pub id: Id_1 }
        pub enum State { kept, Open }
        pub enum Other { held(u32), Open }
        pub struct Id_1(pub String);
        ",
        &roots,
    );
    assert!(schema.is_ok(), "{schema:?}");
}

// Scenario: a command and a query named `message`, and a command's parameter
// of the name, each of which would hide the `message` the Rust layer's
// functions of them call; a scalar `hash_value` of a table a shell sends,
// beside which the Swift layer's type has its `hashValue`. Refused. A view
// named `message`, its parameter and a table's field, and `hash_value` of a
// table a shell only reads, are not.
#[test]
fn a_name_a_typed_layer_does_not_compile_with_is_refused() {
    assert_eq!(
        refused(
            "
            pub struct Shown { pub hash_value: u64, pub message: String }
            impl Shelf { pub fn send(&mut self, message: String, shown: Shown) {} }
            ",
            &sent(vec![
                (parse_quote!(message), parse_quote!(String)),
                (parse_quote!(shown), parse_quote!(Shown)),
            ]),
        ),
        [
            told(
                "hash_value",
                "is reserved in Swift",
                "field `hash_value` of `Shown` (crate::fixture:7:36)",
                &["every `Hashable` value of Swift has a `hashValue`"],
            ),
            told(
                "message",
                "is taken by the generated Rust code",
                "parameter `message` of `Shelf::send` (crate::fixture:8:49)",
                &["the Rust typed layer calls its `message`, which the parameter would hide"],
            ),
        ]
    );
    let mut calls = sent(Vec::new());
    calls.models[0].commands[0].name = parse_quote!(message);
    calls.models[0].queries.push(CallRoot {
        name: parse_quote!(message),
        params: Vec::new(),
        returns: Some(parse_quote!(u32)),
    });
    assert_eq!(
        refused(
            "
            pub struct Shown { pub kind: Kind }
            impl Shelf { pub fn message(&mut self) {} }
            ",
            &calls,
        ),
        [
            told(
                "message",
                "is taken by the generated Rust code",
                "command `message` of `Shelf` (crate::fixture:8:33)",
                &["the Rust typed layer calls its `message`, which the call's function would hide"],
            ),
            told(
                "message",
                "is taken by the generated Rust code",
                "query `message` of `Shelf` (crate::fixture:8:33)",
                &["the Rust typed layer calls its `message`, which the call's function would hide"],
            ),
        ]
    );
    let mut read = shown();
    read.views[0].params = vec![(parse_quote!(message), parse_quote!(String))];
    read.views.push(ViewRoot {
        name: parse_quote!(message),
        params: vec![(parse_quote!(at), parse_quote!(u32))],
        returns: Some(parse_quote!(Shown)),
    });
    taken(
        "pub struct Shown { pub hash_value: u64, pub message: String }",
        &read,
    );
    taken(
        "pub struct Shown { pub hash_value: String, pub kind: Kind }",
        &sent(vec![(parse_quote!(shown), parse_quote!(Shown))]),
    );
}

// Scenario: names refused where the app names each kind of thing: a field
// of a variant, a parameter of a command, of a query, of a view and of a
// shell function, a view and a shell function; and two of one file. Each is
// told with its place, in the order of the file.
#[test]
fn each_kind_of_name_is_told_with_its_place() {
    let reader = || vec![(parse_quote!(reader), parse_quote!(u32))];
    let mut roots = sent(reader());
    roots.models[0].queries.push(CallRoot {
        name: parse_quote!(ask),
        params: reader(),
        returns: Some(parse_quote!(Shown)),
    });
    roots.views = shown().views;
    roots.views[0].params = reader();
    roots.views.push(ViewRoot {
        name: parse_quote!(_hidden),
        params: vec![(parse_quote!(at), parse_quote!(u32))],
        returns: Some(parse_quote!(Shown)),
    });
    roots.shell_fns = vec![
        ShellFnRoot {
            name: parse_quote!(_halved),
            params: Some(vec![(parse_quote!(count), parse_quote!(u32))]),
            returns: Some(parse_quote!(u32)),
        },
        ShellFnRoot {
            name: parse_quote!(doubled),
            params: Some(reader()),
            returns: Some(parse_quote!(u32)),
        },
    ];
    let source = "
        pub struct Shown { pub state: State }
        pub enum State { Open { reader: String }, Kept }
        impl Shelf {
            pub fn send(&mut self, reader: u32) {}
            pub fn ask(&self, reader: u32) -> Shown {}
        }
        #[amboss::view]
        pub fn shown(shelf: &Shelf, reader: u32) -> Shown {}
        #[amboss::view]
        pub fn _hidden(shelf: &Shelf, at: u32) -> Shown {}
        #[amboss::shell_fn]
        pub fn doubled(reader: u32) -> u32 {}
        #[amboss::shell_fn]
        pub fn _halved(count: u32) -> u32 {}
        ";
    let reader = |what: &str| {
        told(
            "reader",
            "is taken by the generated Dart code",
            what,
            &["flatc's Dart reader has a `reader` of its own"],
        )
    };
    let private = |name: &str, what: &str, dart: &str| {
        told(
            name,
            "is no name in the generated Dart code",
            what,
            &[&format!(
                "Dart takes `{dart}` for one private to its library"
            )],
        )
    };
    assert_eq!(
        refused(source, &roots),
        [
            reader("field `reader` of `State::Open` (crate::fixture:8:33)"),
            reader("parameter `reader` of `Shelf::send` (crate::fixture:10:36)"),
            reader("parameter `reader` of `Shelf::ask` (crate::fixture:11:31)"),
            reader("parameter `reader` of the view `shown` (crate::fixture:14:37)"),
            private(
                "_hidden",
                "view `_hidden` (crate::fixture:16:16)",
                "_Hidden"
            ),
            reader("parameter `reader` of the shell function `doubled` (crate::fixture:18:24)"),
            private(
                "_halved",
                "shell function `_halved` (crate::fixture:20:16)",
                "_Halved"
            ),
        ]
    );
}

/// The phrases' part of a catalog of one text, with one value named so.
fn phrases_part(value: &str) -> Schema {
    let value: syn::Ident = syn::parse_str(value).expect("an identifier");
    Schema {
        types: vec![
            CrossingType {
                name: PHRASE_UNION.to_string(),
                origin: Origin::Generated {
                    ident: parse_quote!(CorePhrase),
                },
                shape: Shape::Union(vec![UnionMember {
                    variant: parse_quote!(Shelved),
                    table: "CorePhrase_Shelved".to_string(),
                }]),
            },
            CrossingType {
                name: "CorePhrase_Shelved".to_string(),
                origin: Origin::Variant {
                    owner: parse_quote!(CorePhrase),
                    variant: parse_quote!(Shelved),
                },
                shape: Shape::Table(vec![Field {
                    name: value.to_string(),
                    member: Some(syn::Member::Named(value)),
                    mapped: Mapped::Text(Text::String),
                    flat: FlatType::String,
                    slot: 0,
                }]),
            },
        ],
        views: Vec::new(),
        shell_fns: Vec::new(),
        withheld: std::collections::BTreeSet::new(),
    }
}

// Scenario: the phrases' part of a catalog whose text has a value `reader`,
// merged into the app's schema. Refused, naming the text's phrase and the
// value; a value `title` merges.
#[test]
fn a_part_merged_in_is_checked_too() {
    let app = || taken("pub struct Shown { pub title: String }", &shown());
    let refused = app()
        .merged(phrases_part("reader"))
        .expect_err("a value flatc's Dart cannot take");
    assert_eq!(
        refused.names,
        [told(
            "reader",
            "is taken by the generated Dart code",
            "field `reader` of `CorePhrase::Shelved`",
            &["flatc's Dart reader has a `reader` of its own"],
        )]
    );
    let merged = app()
        .merged(phrases_part("title"))
        .expect("the parts agree");
    assert!(emit_fbs(&merged.types).contains("table CorePhrase_Shelved"));
}
