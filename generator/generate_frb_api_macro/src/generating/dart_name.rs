/// What FRB's codegen names a parameter or a field in Dart: its name without
/// the `r#`, in camel case, an underscore after one of Dart's keywords.
pub(crate) fn dart_name(rust_name: &str) -> String {
    let name = stringcase::camel_case(rust_name.strip_prefix("r#").unwrap_or(rust_name));
    match DART_KEYWORDS.contains(&name.as_str()) {
        true => format!("{name}_"),
        false => name,
    }
}

/// The words `flutter_rust_bridge_codegen` 2.13 takes for Dart's keywords.
const DART_KEYWORDS: [&str; 63] = [
    "Function",
    "abstract",
    "as",
    "assert",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "covariant",
    "default",
    "deferred",
    "do",
    "dynamic",
    "else",
    "enum",
    "export",
    "extends",
    "extension",
    "external",
    "factory",
    "false",
    "final",
    "finally",
    "for",
    "get",
    "hide",
    "if",
    "implements",
    "import",
    "in",
    "interface",
    "is",
    "late",
    "library",
    "mixin",
    "new",
    "null",
    "on",
    "operator",
    "part",
    "required",
    "rethrow",
    "return",
    "set",
    "show",
    "static",
    "super",
    "switch",
    "sync",
    "this",
    "throw",
    "true",
    "try",
    "typedef",
    "var",
    "void",
    "while",
    "with",
    "yield",
];

#[cfg(test)]
mod tests {
    use super::dart_name;

    // Scenario: names of parameters – a plain one, a raw one, a keyword of
    // Dart that is none of Rust's, one that is both's.
    #[test]
    fn a_parameter_is_named_as_frb_names_it() {
        assert_eq!(dart_name("max_loans"), "maxLoans");
        assert_eq!(dart_name("r#type"), "type");
        assert_eq!(dart_name("is"), "is_");
        assert_eq!(dart_name("r#in"), "in_");
    }
}
