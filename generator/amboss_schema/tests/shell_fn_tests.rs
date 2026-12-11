//! The shell functions in the schema (`#[amboss::shell_fn]`): each
//! function's tables – its arguments' and its result's –, its kind, and
//! what the four typed layers write for them, each against its golden
//! file.

use std::path::PathBuf;

use amboss_schema::{
    Origin, Roots, Schema, SchemaError, Shape, ShellFnRoot, TypeRegistry, emit_dart, emit_fbs,
    emit_kotlin, emit_rust, emit_swift, reachable,
};
use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
use pretty_assertions::assert_eq;
use syn::parse_quote;

/// The types the fixture's shell functions take and return.
const GEOMETRY: &str = "
    pub struct Point { pub x: f64, pub y: f64 }
    pub struct Frame { pub at: Point, pub corners: Vec<Point>, pub kind: Kind }
    pub enum Kind { Flat, Lifted }
    pub enum Stamp { Core(u64), Edit(u64) }
    pub struct Base { pub stamp: Option<Stamp>, pub left: HashSet<Stamp> }
    pub struct Unreached { pub left: u32 }
";

fn registry(source: &str) -> TypeRegistry {
    let file = ParsedFile {
        base_path: parse_quote!(geometry),
        source_code: SourceCodeString(source.to_string()),
    };
    TypeRegistry::build([&file]).expect("the fixture parses")
}

fn shell_fn(name: &str, params: Vec<(syn::Ident, syn::Type)>, returns: syn::Type) -> ShellFnRoot {
    ShellFnRoot {
        name: syn::parse_str(name).expect("an identifier"),
        params: Some(params),
        returns: Some(returns),
    }
}

/// Shell functions of every form, in the order of their kinds: one
/// without parameters, one of scalars, one of tables returning a table
/// with a vector, one with an optional parameter and no value for some
/// arguments, one passing a value in and out, one named by a keyword, and
/// one whose parameters are unions named as keywords flatc's Swift escapes
/// (`left`, `right`).
fn roots() -> Roots {
    Roots {
        shell_fns: vec![
            shell_fn("corner", Vec::new(), parse_quote!(Point)),
            shell_fn(
                "frame",
                vec![
                    (parse_quote!(at), parse_quote!(Point)),
                    (parse_quote!(to), parse_quote!(Point)),
                    (parse_quote!(kind), parse_quote!(Kind)),
                ],
                parse_quote!(Frame),
            ),
            shell_fn(
                "nearest",
                vec![
                    (parse_quote!(spots), parse_quote!(Vec<Point>)),
                    (parse_quote!(within), parse_quote!(Option<f64>)),
                ],
                parse_quote!(Option<Point>),
            ),
            shell_fn(
                "r#move",
                vec![
                    (parse_quote!(base), parse_quote!(Base)),
                    (parse_quote!(number), parse_quote!(u64)),
                ],
                parse_quote!((Base, Stamp)),
            ),
            shell_fn(
                "shelf_width",
                vec![
                    (parse_quote!(books), parse_quote!(u32)),
                    (parse_quote!(spine), parse_quote!(f64)),
                ],
                parse_quote!(f64),
            ),
            shell_fn(
                "title_case",
                vec![(parse_quote!(title), parse_quote!(String))],
                parse_quote!(String),
            ),
            shell_fn(
                "later",
                vec![
                    (parse_quote!(left), parse_quote!(Stamp)),
                    (parse_quote!(right), parse_quote!(Stamp)),
                ],
                parse_quote!(Stamp),
            ),
        ],
        ..Roots::default()
    }
}

fn schema() -> Schema {
    reachable(&registry(GEOMETRY), &[], &roots()).expect("the fixture maps")
}

fn refused(roots: &Roots) -> SchemaError {
    reachable(&registry(GEOMETRY), &[], roots).expect_err("the fixture is refused")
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

fn field_list(fields: &[(&str, &str, u16)]) -> Vec<(String, String, u16)> {
    fields
        .iter()
        .map(|(name, flat, slot)| (name.to_string(), flat.to_string(), *slot))
        .collect()
}

// Scenario: shell functions of every form. Each has a table of its
// arguments, a field per parameter in their order – none for a function
// without parameters –, and a table of its result around the value; the
// types they take and return are reached through them, others not.
#[test]
fn a_shell_function_has_a_table_of_its_arguments_and_one_of_its_result() {
    let schema = schema();
    assert!(schema.get("ShellFnArgs_Corner").is_none());
    assert_eq!(
        fields(&schema, "ShellFnResult_Corner"),
        field_list(&[("value", "Point", 0)])
    );
    assert_eq!(
        fields(&schema, "ShellFnArgs_Frame"),
        field_list(&[("at", "Point", 0), ("to", "Point", 1), ("kind", "Kind", 2)])
    );
    assert_eq!(
        fields(&schema, "ShellFnResult_Frame"),
        field_list(&[("value", "Frame", 0)])
    );
    assert_eq!(
        fields(&schema, "ShellFnArgs_ShelfWidth"),
        field_list(&[("books", "uint", 0), ("spine", "double", 1)])
    );
    assert_eq!(
        fields(&schema, "ShellFnResult_ShelfWidth"),
        field_list(&[("value", "double", 0)])
    );
    assert_eq!(
        fields(&schema, "ShellFnArgs_Nearest"),
        field_list(&[("spots", "[Point]", 0), ("within", "OptF64", 1)])
    );
    assert_eq!(
        fields(&schema, "ShellFnArgs_Move"),
        field_list(&[("base", "Base", 0), ("number", "ulong", 1)])
    );
    assert!(schema.get("Stamp_Edit").is_some());
    assert!(schema.get("Unreached").is_none());
    assert!(matches!(
        &schema.get("ShellFnArgs_Frame").expect("in the schema").origin,
        Origin::ShellFnArgs { function } if function == "frame"
    ));
    assert!(matches!(
        &schema.get("ShellFnResult_Frame").expect("in the schema").origin,
        Origin::ShellFnResult { function } if function == "frame"
    ));
}

// Scenario: the functions in the order the roots name them. A function's
// kind is its place; it names its tables, a raw identifier by the name it
// names.
#[test]
fn a_shell_functions_kind_is_its_place() {
    let schema = schema();
    let kinds: Vec<(String, u16, Option<&str>, &str)> = schema
        .shell_fns
        .iter()
        .map(|shell_fn| {
            (
                shell_fn.function.to_string(),
                shell_fn.kind,
                shell_fn.args.as_deref(),
                shell_fn.result.as_str(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("corner".to_string(), 0, None, "ShellFnResult_Corner"),
            (
                "frame".to_string(),
                1,
                Some("ShellFnArgs_Frame"),
                "ShellFnResult_Frame"
            ),
            (
                "nearest".to_string(),
                2,
                Some("ShellFnArgs_Nearest"),
                "ShellFnResult_Nearest"
            ),
            (
                "move".to_string(),
                3,
                Some("ShellFnArgs_Move"),
                "ShellFnResult_Move"
            ),
            (
                "shelf_width".to_string(),
                4,
                Some("ShellFnArgs_ShelfWidth"),
                "ShellFnResult_ShelfWidth"
            ),
            (
                "title_case".to_string(),
                5,
                Some("ShellFnArgs_TitleCase"),
                "ShellFnResult_TitleCase"
            ),
            (
                "later".to_string(),
                6,
                Some("ShellFnArgs_Later"),
                "ShellFnResult_Later"
            ),
        ]
    );
    assert!(
        schema
            .shell_fns
            .iter()
            .all(|shell_fn| shell_fn.returns.is_some())
    );
}

// Scenario: a function taking a type the schema cannot map and one
// returning such a type. Both are refused, each naming the function and
// whether it is a parameter or the result.
#[test]
fn a_type_no_shell_can_read_is_refused_naming_the_function() {
    let refused = refused(&Roots {
        shell_fns: vec![
            shell_fn(
                "taken",
                vec![(parse_quote!(wide), parse_quote!(u128))],
                parse_quote!(u8),
            ),
            shell_fn("given", Vec::new(), parse_quote!(Missing)),
        ],
        ..Roots::default()
    });
    let problems = refused.problems.join("\n");
    assert!(
        problems.contains("the shell function `taken`"),
        "{problems}"
    );
    assert!(
        problems.contains("the result of the shell function `given`"),
        "{problems}"
    );
}

// Scenario: the app's schema and a part, both with shell functions. Their
// kinds would clash: refused. A part without takes the app's.
#[test]
fn only_one_part_of_a_schema_holds_shell_functions() {
    let refused = schema().merged(schema()).expect_err("two sets of kinds");
    assert_eq!(
        refused.problems,
        ["both parts of the schema hold shell functions: their kinds would clash"]
    );
    let part = reachable(&registry(GEOMETRY), &[], &Roots::default()).expect("an empty part");
    let merged = schema().merged(part).expect("the parts merge");
    assert_eq!(merged.shell_fns.len(), 7);
}

// Scenario: the `.fbs` of the functions. It declares each function's
// tables; the same roots emit the same bytes.
#[test]
fn the_fbs_declares_the_functions_tables() {
    let fbs = emit_fbs(&schema().types);
    for table in [
        "table ShellFnArgs_Frame {\n  at: Point;\n  to: Point;\n  kind: Kind;\n}",
        "table ShellFnResult_Frame {\n  value: Frame (required);\n}",
        "table ShellFnResult_Nearest {\n  value: Point;\n}",
        "table ShellFnResult_ShelfWidth {\n  value: double;\n}",
    ] {
        assert!(fbs.contains(table), "{table}\n\n{fbs}");
    }
    assert_eq!(fbs, emit_fbs(&schema().types));
}

// Scenario: a shell function whose parameters are unions named `left` and
// `right` – keywords flatc's Swift escapes, whose verifier would visit the
// type at `left_Type`, which flatc never declares. Its arguments' table
// names them `amboss_left` and `amboss_right` in the `.fbs`, at their
// slots; every layer's function takes them as `left` and `right`, and no
// layer shows the `.fbs` names.
#[test]
fn a_parameter_flatc_cannot_take_is_renamed_in_the_fbs() {
    let schema = schema();
    assert_eq!(
        fields(&schema, "ShellFnArgs_Later"),
        field_list(&[("left", "Stamp", 0), ("right", "Stamp", 2)])
    );
    let fbs = emit_fbs(&schema.types);
    assert!(
        fbs.contains("table ShellFnArgs_Later {\n  amboss_left: Stamp;\n  amboss_right: Stamp;\n}"),
        "{fbs}"
    );
    let [(_, _, dart), (_, _, kotlin), (_, _, swift), (_, _, rust)] = goldens();
    for (layer, expected) in [
        (
            &dart,
            "Stamp later({required StampT left, required StampT right}) {",
        ),
        (&kotlin, "fun later(left: Stamp, right: Stamp): Stamp {"),
        (
            &swift,
            "public func later(left: Stamp, right: Stamp) throws -> Stamp {",
        ),
        (
            &rust,
            "pub fn later(&self, left: Stamp, right: Stamp) -> Result<Stamp, CallError<E>> {",
        ),
    ] {
        assert!(layer.contains(expected), "{expected}\n\n{layer}");
        assert!(!layer.contains("amboss_left"), "{layer}");
    }
}

/// A typed layer's golden file of the functions: its folder under
/// `tests/`, its file, and the layer as written now.
fn goldens() -> [(&'static str, &'static str, String); 4] {
    let schema = schema();
    [
        (
            "dart",
            "shell_fns.dart",
            emit_dart(&schema, "app_amboss_generated.dart").expect("the Dart layer is written"),
        ),
        (
            "kotlin",
            "shell_fns.kt",
            emit_kotlin(&schema, "app.amboss").expect("the Kotlin layer is written"),
        ),
        (
            "swift",
            "shell_fns.swift",
            emit_swift(&schema, "app_generated.swift").expect("the Swift layer is written"),
        ),
        (
            "rust",
            "shell_fns.rs",
            emit_rust(&schema, "app_wiring::flat").expect("the Rust layer is written"),
        ),
    ]
}

fn golden_path(folder: &str, file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(folder)
        .join(file)
}

// Scenario: the four typed layers of the functions, each against its
// golden file – `ShellFns` over the call, a typed function per shell
// function. A change of a layer regenerates them: `cargo test -p
// amboss_schema --test shell_fn_tests -- --ignored regenerate_goldens`.
#[test]
fn each_layer_is_its_golden() {
    for (folder, file, layer) in goldens() {
        let golden = std::fs::read_to_string(golden_path(folder, file)).unwrap_or_default();
        assert_eq!(
            layer, golden,
            "tests/{folder}/{file} differs: regenerate it with `cargo test -p amboss_schema \
             --test shell_fn_tests -- --ignored regenerate_goldens`"
        );
    }
}

#[test]
#[ignore = "rewrites tests/{dart,kotlin,swift,rust}/shell_fns.*"]
fn regenerate_goldens() {
    for (folder, file, layer) in goldens() {
        std::fs::write(golden_path(folder, file), layer).expect("the golden is written");
    }
}

// Scenario: each layer's `ShellFns`. It is made over the call – the kind
// and the arguments' bytes in, the result's bytes out –, and holds a
// typed function per shell function, which calls with the function's
// kind; a function without parameters sends no bytes.
#[test]
fn each_layer_writes_a_typed_function_per_shell_function() {
    let [(_, _, dart), (_, _, kotlin), (_, _, swift), (_, _, rust)] = goldens();
    for expected in [
        "typedef ShellCall = $typed.Uint8List Function($core.int kind, $typed.Uint8List args);",
        "const ShellFns(ShellCall call) : _call = call;",
        "$core.double shelfWidth({required $core.int books, required $core.double spine}) {",
        "return ShellFnResult_ShelfWidth(_call(4, $args)).value;",
        "final $args = $typed.Uint8List(0);\n    return ShellFnResult_Corner(_call(0, $args)).value;",
        "Point? nearest({required $core.List<PointT> spots, $core.double? within}) {",
    ] {
        assert!(dart.contains(expected), "{expected}\n\n{dart}");
    }
    for expected in [
        "fun interface ShellCall {\n    fun call(kind: kotlin.Int, args: kotlin.ByteArray): kotlin.ByteArray\n}",
        "class ShellFns(private val _call: ShellCall) {",
        "fun shelfWidth(books: kotlin.UInt, spine: kotlin.Double): kotlin.Double {",
        "return ShellFnResult_ShelfWidth.fromBytes(_call.call(4, _args)).value",
        "val _args = kotlin.ByteArray(0)\n        return ShellFnResult_Corner.fromBytes(_call.call(0, _args)).value",
        "fun nearest(spots: kotlin.collections.List<Point>, within: kotlin.Double? = null): Point? {",
    ] {
        assert!(kotlin.contains(expected), "{expected}\n\n{kotlin}");
    }
    for expected in [
        "public typealias ShellCall = @Sendable (Swift.UInt16, [Swift.UInt8]) throws -> [Swift.UInt8]",
        "public init(call: @escaping ShellCall) {",
        "public func shelfWidth(books: Swift.UInt32, spine: Swift.Double) throws -> Swift.Double {",
        "return try ShellFnResult_ShelfWidth(__call(4, __args)).value",
        "let __args: [Swift.UInt8] = []\n    return try ShellFnResult_Corner(__call(0, __args)).value",
        "public func nearest(spots: [Point], within: Swift.Double? = nil) throws -> Point? {",
    ] {
        assert!(swift.contains(expected), "{expected}\n\n{swift}");
    }
    for expected in [
        "pub struct ShellFns<C>(pub C);",
        "C: Fn(u16, &[u8]) -> Result<Vec<u8>, E>,",
        "pub fn shelf_width(&self, books: u32, spine: f64) -> Result<f64, CallError<E>> {",
        "let __bytes = (self.0)(4, __args).map_err(CallError::Call)?;",
        "let __args: &[u8] = &[];\n            let __bytes = (self.0)(0, __args).map_err(CallError::Call)?;",
        "pub fn r#move(\n            &self,\n            base: Base,\n            number: u64,\n        ) -> Result<(Base, Stamp), CallError<E>> {",
    ] {
        assert!(rust.contains(expected), "{expected}\n\n{rust}");
    }
}

// Scenario: a shell function whose name a layer cannot take – one of the
// Rust layer's own, private in Dart. Refused, naming the function.
#[test]
fn a_function_a_layer_cannot_name_is_refused() {
    let roots = Roots {
        shell_fns: vec![shell_fn("__held", Vec::new(), parse_quote!(u8))],
        ..Roots::default()
    };
    assert_eq!(
        refused(&roots).names,
        [
            "the name `__held` is taken by the generated Rust code, is no name in the generated \
             Dart code and has to change: shell function `__held`\n  \
             Dart takes `_Held` for one private to its library\n  \
             the Rust typed layer's own names begin with `__`"
        ]
    );
}
