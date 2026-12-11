//! The names `flatc --dart` 25.9.23 gives a schema's types and fields, so
//! the typed layer calls flatc's readers by their exact names: its namer
//! (`include/codegen/namer.h`, configured in `src/idl_gen_dart.cpp`) makes
//! a type UpperCamel and a field lowerCamel – both from snake case
//! (`CamelToSnake`, then `ToCamelCase`, `src/util.cpp`) – and then prefixes
//! a Dart keyword with `$`. And the layer's own name for a field
//! ([`dart_member`]).

use super::OBJECT_MEMBERS;
use crate::flatc_names::{camel_to_snake, to_camel_case};

/// The name of flatc's Dart class for the schema type `name`
/// (`Shape_Circle` is `ShapeCircle`, `UIState` is `Uistate`).
pub fn dart_type(name: &str) -> String {
    escape_keyword(to_camel_case(&camel_to_snake(name), true))
}

/// The name of flatc's Dart getter for the field `name` (`maybe_count` is
/// `maybeCount`, `default` is `$default`); a union's type tag is the field
/// `<name>_type`.
pub fn dart_field(name: &str) -> String {
    escape_keyword(to_camel_case(&camel_to_snake(name), false))
}

/// The typed layer's name for the field `name` – a field of its classes,
/// a parameter of its functions –: flatc's getter's of the app's name
/// ([`dart_field`]), and `$` before one no Dart class declares as a public
/// field of its own – a member of `Object`, a private name – (`default`
/// is `$default`, `to_string` `$toString`, `_hidden` `$_Hidden`). flatc's
/// getter of such a field is of its name in the `.fbs`
/// ([`crate::Field::fbs_name`]).
pub fn dart_member(name: &str) -> String {
    let member = dart_field(name);
    if member.starts_with('_') || OBJECT_MEMBERS.contains(&member.as_str()) {
        format!("${member}")
    } else {
        member
    }
}

/// `$` before a Dart keyword, as flatc's namer escapes it.
pub(crate) fn escape_keyword(name: String) -> String {
    if DART_KEYWORDS.contains(&name.as_str()) {
        format!("${name}")
    } else {
        name
    }
}

/// The keywords flatc's Dart generator escapes (`DartKeywords()` in
/// `src/idl_gen_dart.cpp`).
const DART_KEYWORDS: &[&str] = &[
    "abstract",
    "else",
    "import",
    "show",
    "as",
    "enum",
    "in",
    "static",
    "assert",
    "export",
    "interface",
    "super",
    "async",
    "extends",
    "is",
    "switch",
    "await",
    "extension",
    "late",
    "sync",
    "break",
    "external",
    "library",
    "this",
    "case",
    "factory",
    "mixin",
    "throw",
    "catch",
    "false",
    "new",
    "true",
    "class",
    "final",
    "null",
    "try",
    "const",
    "finally",
    "on",
    "typedef",
    "continue",
    "for",
    "operator",
    "var",
    "covariant",
    "Function",
    "part",
    "void",
    "default",
    "get",
    "required",
    "while",
    "deferred",
    "hide",
    "rethrow",
    "with",
    "do",
    "if",
    "return",
    "yield",
    "dynamic",
    "implements",
    "set",
];

#[cfg(test)]
mod tests {
    use super::{dart_field, dart_member, dart_type};

    // Scenario: the schema's names as flatc's Dart generator converts them –
    // a variant's table loses its underscore, a run of capitals is one word,
    // a digit after a letter starts a new word but a digit run does not, a
    // tuple's field stays `field0`, a keyword gets `$`.
    #[test]
    fn names_are_flatcs() {
        let types: Vec<String> = [
            "Shape_Circle",
            "OptU32",
            "RootKeyU32Entry",
            "UIState",
            "ViewArgs_Covers",
            "ShelfModelQueryOutcome_CountOf",
            "V2x",
            "Function",
        ]
        .iter()
        .map(|name| dart_type(name))
        .collect();
        assert_eq!(
            types,
            [
                "ShapeCircle",
                "OptU32",
                "RootKeyU32Entry",
                "Uistate",
                "ViewArgsCovers",
                "ShelfModelQueryOutcomeCountOf",
                "V2x",
                "$Function",
            ]
        );
        let fields: Vec<String> = [
            "title",
            "maybe_count",
            "field0",
            "sha256_hash",
            "cover_type",
            "default",
            "get",
            "_hidden",
            "TasksCount",
        ]
        .iter()
        .map(|name| dart_field(name))
        .collect();
        assert_eq!(
            fields,
            [
                "title",
                "maybeCount",
                "field0",
                "sha256Hash",
                "coverType",
                "$default",
                "$get",
                "_Hidden",
                "tasksCount",
            ]
        );
    }

    // Scenario: the layer's own names of fields – flatc's getter's, but a
    // member of `Object` and a private name take a `$` as a keyword does
    // (no class of the layer could declare them as its public field); a
    // keyword keeps flatc's `$`, and `fb` – a name the `.fbs` renames for
    // flatc's readers – is the layer's as it is.
    #[test]
    fn the_layers_names_escape_what_dart_cannot_declare() {
        let members: Vec<String> = [
            "maybe_count",
            "in",
            "on",
            "to_string",
            "hash_code",
            "_hidden",
            "fb",
            "left",
        ]
        .iter()
        .map(|name| dart_member(name))
        .collect();
        assert_eq!(
            members,
            [
                "maybeCount",
                "$in",
                "$on",
                "$toString",
                "$hashCode",
                "$_Hidden",
                "fb",
                "left"
            ]
        );
    }
}
