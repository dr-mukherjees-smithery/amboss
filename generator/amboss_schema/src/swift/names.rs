//! The Swift names: those `flatc --swift` 25.9.23 gives a schema's types
//! and fields (its namer, configured in `src/idl_gen_swift.cpp`: a type's
//! name kept and prefixed with its namespace, `amboss_`; a field
//! lowerCamel from snake case – flatc's `CamelToSnake`, then
//! `ToCamelCase` –; a keyword suffixed with `_`), and the typed layer's
//! own, which take flatc's lowerCamel for a field, a parameter, a
//! function and an enum's case, and escape a keyword with backticks.

use crate::emit::NAMESPACE;
use crate::flatc_names::{camel_to_snake, to_camel_case};

/// The name of flatc's Swift struct for the schema type `name` – a
/// table's reader, the one the layer verifies a buffer with
/// (`Shape_Circle` is `amboss_Shape_Circle`, `Type` is `amboss_Type_`).
pub fn flatc_swift_type(name: &str) -> String {
    format!("{NAMESPACE}_{}", flatc_escape(name.to_string()))
}

/// The name of flatc's Swift accessor for the field `name` – the case of
/// its `VTOFFSET` (`maybe_count` is `maybeCount`, `default` is
/// `default_`); a union's type tag is the field `<name>_type`.
pub fn flatc_swift_field(name: &str) -> String {
    flatc_escape(lower_camel(name))
}

/// The name of flatc's Swift case for the enum variant or the union member
/// `name` (its `LegacySwiftVariant`): a name starting upper case lowered
/// whole, then lowerCamel from snake case, a keyword suffixed with `_`
/// (`Face_Number` is `faceNumber`, `MuLan` is `mulan`, `None` is
/// `none_`).
pub fn flatc_swift_case(name: &str) -> String {
    let lowered = if name.starts_with(|c: char| c.is_ascii_uppercase()) {
        name.to_ascii_lowercase()
    } else {
        name.to_string()
    };
    flatc_escape(to_camel_case(&lowered, false))
}

/// The typed layer's name for a field, a parameter or a function: flatc's
/// lowerCamel, a Swift keyword in backticks (`maybe_count` is
/// `maybeCount`, `default` is `` `default` ``).
pub fn swift_field(name: &str) -> String {
    escape_keyword(lower_camel(name))
}

/// The typed layer's label for the field `name` where a call passes it
/// (`Cover.painted(by: …)`): its name as [`swift_field`]'s, a keyword in
/// backticks only where Swift needs them there (`inout`, `var`, `let`),
/// as the compiler warns of any other.
pub(crate) fn swift_label(name: &str) -> String {
    let label = lower_camel(name);
    if ["inout", "var", "let"].contains(&label.as_str()) {
        format!("`{label}`")
    } else {
        label
    }
}

/// The typed layer's case of an enum's variant or a union's member, by the
/// Rust variant's name: lowerCamel as a field (`TaskOn` is `taskOn`,
/// `HTTP` is `http`).
pub fn swift_case(variant: &str) -> String {
    swift_field(variant)
}

/// The typed layer's name for the schema type, an app's type or one the
/// layer declares: its own name, a Swift keyword in backticks.
pub(crate) fn swift_type(name: &str) -> String {
    escape_keyword(name.to_string())
}

/// flatc's lowerCamel of a name: snake case first.
fn lower_camel(name: &str) -> String {
    to_camel_case(&camel_to_snake(name), false)
}

/// Backticks around a Swift keyword – any identifier may take them, so the
/// list errs on the side of escaping.
fn escape_keyword(name: String) -> String {
    if SWIFT_KEYWORDS.contains(&name.as_str()) {
        format!("`{name}`")
    } else {
        name
    }
}

/// Whether flatc's Swift generator escapes the field `name`'s accessor –
/// a keyword, suffixed with `_` (`in` is `in_`).
pub(crate) fn flatc_escapes(name: &str) -> bool {
    FLATC_SWIFT_KEYWORDS.contains(&lower_camel(name).as_str())
}

/// `_` after a keyword flatc's Swift generator escapes.
fn flatc_escape(name: String) -> String {
    if FLATC_SWIFT_KEYWORDS.contains(&name.as_str()) {
        format!("{name}_")
    } else {
        name
    }
}

/// The keywords Swift reserves for declarations, statements, expressions
/// and types – an identifier of their name needs backticks –, with `Type`
/// and `Protocol`, which mean the metatype after a dot.
const SWIFT_KEYWORDS: &[&str] = &[
    "associatedtype",
    "borrowing",
    "class",
    "consuming",
    "deinit",
    "enum",
    "extension",
    "fileprivate",
    "func",
    "import",
    "init",
    "inout",
    "internal",
    "let",
    "nonisolated",
    "open",
    "operator",
    "precedencegroup",
    "private",
    "protocol",
    "public",
    "rethrows",
    "static",
    "struct",
    "subscript",
    "typealias",
    "var",
    "break",
    "case",
    "catch",
    "continue",
    "default",
    "defer",
    "do",
    "else",
    "fallthrough",
    "for",
    "guard",
    "if",
    "in",
    "repeat",
    "return",
    "throw",
    "switch",
    "where",
    "while",
    "Any",
    "as",
    "await",
    "false",
    "is",
    "nil",
    "self",
    "Self",
    "super",
    "throws",
    "true",
    "try",
    "Type",
    "Protocol",
];

/// The keywords flatc's Swift generator escapes (`SwiftKeywords()` in
/// `src/idl_gen_swift.cpp`).
const FLATC_SWIFT_KEYWORDS: &[&str] = &[
    "associatedtype",
    "class",
    "deinit",
    "enum",
    "extension",
    "fileprivate",
    "func",
    "import",
    "init",
    "inout",
    "internal",
    "let",
    "open",
    "operator",
    "private",
    "protocol",
    "public",
    "rethrows",
    "static",
    "struct",
    "subscript",
    "typealias",
    "var",
    "break",
    "case",
    "continue",
    "default",
    "defer",
    "do",
    "else",
    "fallthrough",
    "for",
    "guard",
    "if",
    "in",
    "repeat",
    "return",
    "switch",
    "where",
    "while",
    "Any",
    "catch",
    "false",
    "is",
    "nil",
    "super",
    "self",
    "Self",
    "throw",
    "throws",
    "true",
    "try",
    "associativity",
    "convenience",
    "dynamic",
    "didSet",
    "final",
    "get",
    "infix",
    "indirect",
    "lazy",
    "left",
    "mutating",
    "none",
    "nonmutating",
    "optional",
    "override",
    "postfix",
    "precedence",
    "prefix",
    "Protocol",
    "required",
    "right",
    "set",
    "Type",
    "unowned",
    "weak",
    "willSet",
    "Void",
];

#[cfg(test)]
mod tests {
    use super::{
        flatc_swift_case, flatc_swift_field, flatc_swift_type, swift_case, swift_field, swift_label,
    };

    // Scenario: the schema's names as flatc's Swift generator writes them –
    // a type keeps its name behind the namespace (a variant's table its
    // underscore), a keyword gets `_`; a field is lowerCamel, a run of
    // capitals one word, a digit after a letter a new word, a keyword
    // `default_`.
    #[test]
    fn flatcs_names_are_kept_types_and_lower_camel_fields() {
        let types: Vec<String> = ["Shape_Circle", "UIState", "Type", "ViewArgs_Covers"]
            .iter()
            .map(|name| flatc_swift_type(name))
            .collect();
        assert_eq!(
            types,
            [
                "amboss_Shape_Circle",
                "amboss_UIState",
                "amboss_Type_",
                "amboss_ViewArgs_Covers"
            ]
        );
        let fields: Vec<String> = [
            "maybe_count",
            "sha256_hash",
            "cover_type",
            "default",
            "none",
            "TasksCount",
        ]
        .iter()
        .map(|name| flatc_swift_field(name))
        .collect();
        assert_eq!(
            fields,
            [
                "maybeCount",
                "sha256Hash",
                "coverType",
                "default_",
                "none_",
                "tasksCount"
            ]
        );
    }

    // Scenario: flatc's Swift cases of an enum's variants and a union's
    // members – a name starting upper case lowered whole, so a capital
    // inside starts no word; an underscore does; a keyword gets `_`.
    #[test]
    fn flatcs_cases_lower_a_capitalised_name_whole() {
        assert_eq!(
            ["Face_Number", "MuLan", "None", "red", "Cover_PlainText"].map(flatc_swift_case),
            ["faceNumber", "mulan", "none_", "red", "coverPlaintext"]
        );
    }

    // Scenario: the layer's own names – lowerCamel as flatc's, a Swift
    // keyword in backticks, a word flatc escapes but Swift does not reserve
    // (`none`, `get`) as it is; an enum's case by its variant; a call's
    // label in backticks only for the three keywords Swift refuses there.
    #[test]
    fn the_layers_names_escape_a_keyword_in_backticks() {
        let names: Vec<String> = ["maybe_count", "default", "self", "none", "get"]
            .iter()
            .map(|name| swift_field(name))
            .collect();
        assert_eq!(names, ["maybeCount", "`default`", "`self`", "none", "get"]);
        assert_eq!(
            ["TaskOn", "HTTP", "NotPersisted", "Default"].map(swift_case),
            ["taskOn", "http", "notPersisted", "`default`"]
        );
        assert_eq!(
            ["open", "default", "var", "inout", "day_number"].map(swift_label),
            ["open", "default", "`var`", "`inout`", "dayNumber"]
        );
    }
}
