//! flatc 25.9.23's case conversion (`src/util.cpp`), which its namers
//! (`include/codegen/namer.h`) run a schema's names through for every
//! language: each typed layer names flatc's classes and getters with these,
//! and its own keyword escaping on top (`dart::names`, `kotlin::names`).
//! And a field's name in the `.fbs` ([`fbs_field`]): the app's, renamed
//! where flatc's code of a shell would not compile with it.

/// What the `.fbs` puts before a field's name that flatc's code of a shell
/// does not compile with ([`fbs_field`]).
pub(crate) const FBS_FIELD_PREFIX: &str = "amboss_";

/// The name the `.fbs` gives the field `name` – a union's where `union` –:
/// the app's, or `amboss_<name>` where flatc 25.9.23's code of a shell does
/// not compile with it ([`breaks_flatc`]). The bytes hold a field by its
/// slot, never by its name, and every typed layer names the field as the
/// app does: the prefix shows in flatc's code alone (`ambossIn`).
pub(crate) fn fbs_field(name: &str, union: bool) -> String {
    if breaks_flatc(name, union) {
        format!("{FBS_FIELD_PREFIX}{name}")
    } else {
        name.to_string()
    }
}

/// Whether flatc's code of a shell does not compile with a field named
/// `name` – a union's where `union` –: its Dart readers
/// ([`crate::dart::flatc_breaks_on`]: a union named as a keyword, a getter
/// `fb`, a member of `Object`, a private one) or its Swift code
/// ([`crate::swift::flatc_breaks_on`]: a union named as a keyword).
pub(crate) fn breaks_flatc(name: &str, union: bool) -> bool {
    crate::dart::flatc_breaks_on(name, union) || crate::swift::flatc_breaks_on(name, union)
}

/// flatc's `CamelToSnake`: lower case, an underscore before a capital or a
/// digit that follows a lower-case letter, and before a non-digit that
/// follows a digit.
pub(crate) fn camel_to_snake(input: &str) -> String {
    let mut snake = String::new();
    let mut previous: Option<char> = None;
    for c in input.chars() {
        match previous {
            None => snake.push(c.to_ascii_lowercase()),
            Some(_) if c == '_' => snake.push('_'),
            Some(before) if !c.is_ascii_lowercase() => {
                if before.is_ascii_lowercase() || (before.is_ascii_digit() && !c.is_ascii_digit()) {
                    snake.push('_');
                }
                snake.push(c.to_ascii_lowercase());
            }
            Some(_) => snake.push(c),
        }
        previous = Some(c);
    }
    snake
}

/// flatc's `ToCamelCase`: the first letter upper or lower case, each
/// character after an underscore upper case and the underscore dropped –
/// a leading underscore kept, the letter after it upper case, a trailing
/// one kept.
pub(crate) fn to_camel_case(input: &str, upper: bool) -> String {
    let mut camel = String::new();
    let mut chars = input.chars().peekable();
    let mut first = true;
    while let Some(c) = chars.next() {
        if first && c == '_' {
            camel.push('_');
            if let Some(next) = chars.next_if(char::is_ascii_alphabetic) {
                camel.push(next.to_ascii_uppercase());
            }
        } else if first {
            camel.push(if upper {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            });
        } else if c == '_' && chars.peek().is_some() {
            if let Some(next) = chars.next() {
                camel.push(next.to_ascii_uppercase());
            }
        } else {
            camel.push(c);
        }
        first = false;
    }
    camel
}

#[cfg(test)]
mod tests {
    use super::fbs_field;

    // Scenario: the `.fbs` names of fields flatc's code of a shell does not
    // compile with – a union named as a keyword flatc's Swift escapes
    // (`left`, `right`, `in`) or its Dart (`on`, `in`), a field flatc's
    // Dart names `fb`, as a member of `Object` (`to_string` is `toString`)
    // or private (`_hidden`) – take `amboss_`; a scalar named as a keyword
    // (flatc escapes it, and its code compiles) and any other name are the
    // app's.
    #[test]
    fn a_field_flatc_cannot_take_is_renamed_in_the_fbs() {
        let unions: Vec<String> = ["left", "right", "in", "on", "fb", "cover", "mime_type"]
            .iter()
            .map(|name| fbs_field(name, true))
            .collect();
        assert_eq!(
            unions,
            [
                "amboss_left",
                "amboss_right",
                "amboss_in",
                "amboss_on",
                "amboss_fb",
                "cover",
                "mime_type"
            ]
        );
        let scalars: Vec<String> = [
            "left",
            "in",
            "default",
            "fb",
            "to_string",
            "_hidden",
            "flat",
        ]
        .iter()
        .map(|name| fbs_field(name, false))
        .collect();
        assert_eq!(
            scalars,
            [
                "left",
                "in",
                "default",
                "amboss_fb",
                "amboss_to_string",
                "amboss__hidden",
                "flat"
            ]
        );
    }
}
