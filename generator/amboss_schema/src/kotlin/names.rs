//! The names the Kotlin typed layer gives a schema's types and fields:
//! the ones `flatc --kotlin` 25.9.23 gives them, so a shell's Kotlin reads
//! as flatc's own would. Its namer (`KotlinDefaultConfig()` in
//! `src/idl_gen_kotlin.cpp`) keeps a type's name and makes a field
//! lowerCamel from snake case (`CamelToSnake`, then `ToCamelCase`,
//! `src/util.cpp`) – each after it appended `_` to a Kotlin keyword,
//! before the case is converted. The layer escapes a type's keyword so;
//! a field's it puts in backticks instead, so the field keeps the app's
//! name (`in` is `` `in` ``): no code of flatc's reads the bytes.

use super::HARD_KEYWORDS;
use crate::flatc_names::{camel_to_snake, to_camel_case};

/// The typed layer's class of the schema type `name`, as flatc's Kotlin
/// names it: the name kept (`Shape_Circle`, `UIState`), a keyword's
/// escaped (`Any_`).
pub fn kotlin_type(name: &str) -> String {
    escape_keyword(name)
}

/// The typed layer's property of the field `name` – and its name of a
/// function –: lowerCamel as flatc's Kotlin names it, a Kotlin keyword in
/// backticks once its case is converted (`maybe_count` is `maybeCount`,
/// `in` is `` `in` ``, `When` is `` `when` ``).
pub fn kotlin_field(name: &str) -> String {
    let property = to_camel_case(&camel_to_snake(name), false);
    if HARD_KEYWORDS.contains(&property.as_str()) {
        format!("`{property}`")
    } else {
        property
    }
}

/// `_` after a Kotlin keyword, as flatc's namer escapes it.
fn escape_keyword(name: &str) -> String {
    if KOTLIN_KEYWORDS.contains(&name) {
        format!("{name}_")
    } else {
        name.to_string()
    }
}

/// The keywords flatc's Kotlin generator escapes (`KotlinKeywords()` in
/// `src/idl_gen_kotlin.cpp`): Kotlin's hard keywords, `Any` and
/// `Character`.
const KOTLIN_KEYWORDS: &[&str] = &[
    "package",
    "as",
    "typealias",
    "class",
    "this",
    "super",
    "val",
    "var",
    "fun",
    "for",
    "null",
    "true",
    "false",
    "is",
    "in",
    "throw",
    "return",
    "break",
    "continue",
    "object",
    "if",
    "try",
    "else",
    "while",
    "do",
    "when",
    "interface",
    "typeof",
    "Any",
    "Character",
];

#[cfg(test)]
mod tests {
    use super::{kotlin_field, kotlin_type};

    // Scenario: the schema's names as flatc's Kotlin generator converts them
    // – a type keeps its name, underscore and capitals included, but for a
    // keyword's `_`; a field is lowerCamel, a run of capitals one word, a
    // digit after a letter a new word – and, the layer's own, a keyword in
    // backticks once its case is converted (`in` is `` `in` ``, `Is`
    // `` `is` ``), a name flatc's Kotlin escapes but Kotlin takes as it is
    // (`Any` is `any`).
    #[test]
    fn names_are_flatcs() {
        let types: Vec<String> = [
            "Shape_Circle",
            "OptU32",
            "UIState",
            "ViewArgs_Covers",
            "Any",
            "Character",
            "Function",
        ]
        .iter()
        .map(|name| kotlin_type(name))
        .collect();
        assert_eq!(
            types,
            [
                "Shape_Circle",
                "OptU32",
                "UIState",
                "ViewArgs_Covers",
                "Any_",
                "Character_",
                "Function",
            ]
        );
        let fields: Vec<String> = [
            "title",
            "maybe_count",
            "field0",
            "sha256_hash",
            "cover_type",
            "in",
            "object",
            "default",
            "_hidden",
            "TasksCount",
            "Is",
            "Any",
        ]
        .iter()
        .map(|name| kotlin_field(name))
        .collect();
        assert_eq!(
            fields,
            [
                "title",
                "maybeCount",
                "field0",
                "sha256Hash",
                "coverType",
                "`in`",
                "`object`",
                "default",
                "_Hidden",
                "tasksCount",
                "`is`",
                "any",
            ]
        );
    }
}
